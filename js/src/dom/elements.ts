// `<details>`, `<dialog>` and `<img>` elements' DOM API, on top of the renderer's host nodes. What
// needs the renderer (firing events, focus, files) goes through `this.dom`.

import type { LayoutRect } from "../protocol/messages.ts";

interface AttributeHost {
  hasAttribute(name: string): boolean;
  getAttribute(name: string): string | null;
  setAttribute(name: string, value: unknown): void;
  toggleAttribute(name: string, force: boolean): void;
}

interface DetailsHost extends AttributeHost {
  open: boolean;
  dom: { toggled(node: DetailsHost): void };
}

interface DialogHost extends AttributeHost {
  open: boolean;
  isModal?: boolean;
  _returnValue?: string;
  returnValue: unknown;
  close(returnValue?: unknown): void;
  dom: {
    dialogOpened(node: DialogHost): void;
    dialogClosed(node: DialogHost): void;
    dialogEvent(node: DialogHost, type: "cancel"): boolean;
  };
}

interface ImageSize {
  width: number;
  height: number;
}

type DecodedImage = import("@napi-rs/canvas").Image;

interface ImageHost extends AttributeHost {
  props: { src?: unknown };
  isConnected: boolean;
  laidOut(): Partial<LayoutRect>;
  _size?: ImageSize | null;
  _image?: DecodedImage | null;
  size(): ImageSize | null;
  naturalWidth: number;
  naturalHeight: number;
  dom: {
    probeImage(node: ImageHost): void;
    decodeImage(node: ImageHost): void;
    loadImage(node: ImageHost): Promise<void>;
  };
}

export const DetailsNode = {
  get open() {
    return this.hasAttribute("open");
  },
  set open(v: boolean) {
    if (Boolean(v) === this.open) return;
    this.toggleAttribute("open", Boolean(v));
    this.dom.toggled(this);
  },
} satisfies ThisType<DetailsHost>;

// `show()` opens it in place; `showModal()` in the top layer, over a backdrop that keeps the page
// from the pointer, closed by Escape. `close` fires in a later task, as in a browser.
export const DialogNode = {
  get open() {
    return this.hasAttribute("open");
  },
  set open(v: boolean) {
    if (!v) this.isModal = false;
    this.toggleAttribute("open", Boolean(v));
  },
  get returnValue() {
    return this._returnValue ?? "";
  },
  set returnValue(v: unknown) {
    this._returnValue = String(v);
  },
  show() {
    if (this.open && this.isModal) throw new DOMException("The dialog is already open as a modal dialog.", "InvalidStateError");
    if (this.open) return;
    this.open = true;
    this.dom.dialogOpened(this);
  },
  showModal() {
    if (this.open && !this.isModal) throw new DOMException("The dialog is already open as a non-modal dialog.", "InvalidStateError");
    if (this.open) return;
    this.isModal = true;
    this.open = true;
    this.dom.dialogOpened(this);
  },
  close(returnValue?: unknown) {
    if (!this.open) return;
    if (returnValue !== undefined) this.returnValue = returnValue;
    this.open = false;
    this.dom.dialogClosed(this);
  },
  // `cancel` first, which a listener may cancel.
  requestClose(returnValue?: unknown) {
    if (this.open && this.dom.dialogEvent(this, "cancel")) this.close(returnValue);
  },
} satisfies ThisType<DialogHost>;

function imageDimension(image: ImageHost, axis: "width" | "height"): number {
  const rect = image.isConnected ? image.laidOut() : undefined;
  const horizontal = axis === "width";
  if (rect && rect[axis] != null) {
    const padding = rect.layoutPadding ?? rect.padding;
    const border = rect.layoutBorder ?? rect.border;
    const start = horizontal ? 3 : 0;
    const end = horizontal ? 1 : 2;
    const edges = (padding?.[start] ?? 0) + (padding?.[end] ?? 0)
      + (border?.[start] ?? 0) + (border?.[end] ?? 0);
    return Math.max(0, Math.round(rect[axis] - edges));
  }
  const attr = Number.parseInt(image.getAttribute(axis) ?? "", 10);
  if (Number.isFinite(attr) && attr >= 0) return Math.max(0, attr);
  return horizontal ? image.naturalWidth : image.naturalHeight;
}

// `<img>` and `new Image()`. The host draws an image from its file on its own; JS decodes it only
// when something asks: load listeners, `naturalWidth`, `decode()`, a WebGL texture.
// An <img> learns its size from the file's header. Its pixels are decoded only for one that is
// to be drawn (a WebGL texture, a canvas): the host shows the images in the page itself.
export const ImageNode = {
  get complete() {
    return !this.props.src || this._size !== undefined;
  },
  get naturalWidth() {
    return this.size()?.width ?? 0;
  },
  get naturalHeight() {
    return this.size()?.height ?? 0;
  },
  /** { width, height } now; null if it can't be read (a remote one not downloaded yet, a broken one). */
  size() {
    if (this._size === undefined) this.dom.probeImage(this);
    return this._size ?? null;
  },
  // The content box when rendered, or the specified or natural size otherwise.
  get width() {
    return imageDimension(this, "width");
  },
  set width(v: number) {
    this.setAttribute("width", v);
  },
  get height() {
    return imageDimension(this, "height");
  },
  set height(v: number) {
    this.setAttribute("height", v);
  },
  /** The decoded Skia image, now; null if it can't be (a remote one not downloaded yet). */
  decoded() {
    if (this._image === undefined) this.dom.decodeImage(this);
    return this._image ?? null;
  },
  decode() {
    return this.dom.loadImage(this);
  },
} satisfies ThisType<ImageHost>;

function jpegExifOrientation(b: Buffer, start: number, end: number): number | null {
  const ascii = (i: number, n: number) => String.fromCharCode(...b.subarray(i, i + n));
  if (end - start < 14 || ascii(start, 6) !== "Exif\0\0") return null;
  const tiff = start + 6;
  const little = ascii(tiff, 2) === "II";
  if (!little && ascii(tiff, 2) !== "MM") return null;
  const u16 = (i: number) => little ? b.readUInt16LE(i) : b.readUInt16BE(i);
  const u32 = (i: number) => little ? b.readUInt32LE(i) : b.readUInt32BE(i);
  if (tiff + 8 > end || u16(tiff + 2) !== 42) return null;
  const ifd = tiff + u32(tiff + 4);
  if (ifd + 2 > end) return null;
  const entries = u16(ifd);
  for (let i = 0; i < entries; i++) {
    const entry = ifd + 2 + i * 12;
    if (entry + 12 > end) return null;
    if (u16(entry) === 0x0112 && u16(entry + 2) === 3 && u32(entry + 4) === 1) {
      const orientation = u16(entry + 8);
      return orientation >= 1 && orientation <= 8 ? orientation : null;
    }
  }
  return null;
}

/** An image file's pixel size from its header (PNG, JPEG, GIF, WebP, BMP); null for other formats. */
export function imageSize(b: Buffer): ImageSize | null {
  const u16 = (i: number) => (b[i] << 8) | b[i + 1];
  const le16 = (i: number) => b[i] | (b[i + 1] << 8);
  const le24 = (i: number) => b[i] | (b[i + 1] << 8) | (b[i + 2] << 16);
  const ascii = (i: number, n: number) => String.fromCharCode(...b.subarray(i, i + n));
  if (b.length >= 24 && b[0] === 0x89 && ascii(1, 3) === "PNG") return { width: b.readUInt32BE(16), height: b.readUInt32BE(20) };
  if (b.length >= 10 && ascii(0, 4) === "GIF8") return { width: le16(6), height: le16(8) };
  if (b.length >= 26 && ascii(0, 2) === "BM") return { width: b.readInt32LE(18), height: Math.abs(b.readInt32LE(22)) };
  if (b.length >= 30 && ascii(0, 4) === "RIFF" && ascii(8, 4) === "WEBP") {
    const chunk = ascii(12, 4);
    if (chunk === "VP8 ") return { width: le16(26) & 0x3fff, height: le16(28) & 0x3fff };
    if (chunk === "VP8L") return { width: 1 + (((b[22] & 0x3f) << 8) | b[21]), height: 1 + (((b[24] & 0xf) << 10) | (b[23] << 2) | ((b[22] & 0xc0) >> 6)) };
    if (chunk === "VP8X") return { width: 1 + le24(24), height: 1 + le24(27) };
    return null;
  }
  if (b[0] === 0xff && b[1] === 0xd8) {
    // Segments up to the frame header (SOF0-15, except DHT, JPG and DAC). EXIF orientations
    // 5-8 transpose the image; browsers report and draw that oriented size by default.
    let transposed = false;
    for (let i = 2; i + 9 < b.length; ) {
      if (b[i] !== 0xff) return null;
      const marker = b[i + 1];
      const end = i + 2 + u16(i + 2);
      if (marker === 0xe1) {
        const orientation = jpegExifOrientation(b, i + 4, end);
        transposed ||= orientation !== null && orientation >= 5;
      }
      if (marker >= 0xc0 && marker <= 0xcf && marker !== 0xc4 && marker !== 0xc8 && marker !== 0xcc) {
        const width = u16(i + 7);
        const height = u16(i + 5);
        return transposed ? { width: height, height: width } : { width, height };
      }
      i = end;
    }
  }
  return null;
}
