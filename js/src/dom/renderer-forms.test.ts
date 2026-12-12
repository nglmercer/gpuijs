import { commitOps, elementOp, elementOps, hostId, isFrame, isOp, lastSetProps, opsOf, requireOp } from "../../test-validation.ts";
import { waitForRender as tick, captureRender as setup, testListener, testGlobals, type TestEvent, h } from "../../test-fixtures.ts";
import type { HostElement } from "./host-node.ts";
import { expect, test } from "bun:test";
import { useState } from "react";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";

test("change events update target.value and the input seq", async () => {
  let seen: unknown;
  const { r, sent } = setup(h("input", { value: "a", onChange: (e) => (seen = e.target.value) }));
  await tick();
  const [id] = requireOp(commitOps(sent[0])[0], "el");
  r.dispatch({ t: "event", id, type: "change", value: "ab", seq: 1 });
  expect(seen).toBe("ab");
});

test("a host select change updates option selection state", async () => {
  let select!: HostElement;
  const { r } = setup(
    h(
      "select",
      { ref: (n) => (select = n) },
      h("option", { value: "a" }, "A"),
      h("optgroup", null, h("option", { value: "b" }, "B")),
    ),
  );
  await tick();
  expect(select.value).toBe("a");
  expect(select.selectedIndex).toBe(0);
  expect(select.selectedOptions?.map((option) => option.value)).toEqual(["a"]);
  r.dispatch({ t: "event", id: select.hid, type: "change", value: "b" });
  expect(select.value).toBe("b");
  expect(select.selectedIndex).toBe(1);
  expect(select.selectedOptions?.map((option) => option.value)).toEqual(["b"]);
});

test("a script writing a React input's value shows it in the host", async () => {
  let input!: HostElement;
  const { r, sent } = setup(h("input", { ref: (n) => (input = n), placeholder: "pick" }));
  await tick();
  input.value = "Oct 17 to Oct 23";
  await tick();
  expect(lastSetProps(opsOf(sent), input.hid)?.value).toBe("Oct 17 to Oct 23");
  expect(input.value).toBe("Oct 17 to Oct 23");
});

test("Tab skips hidden controls, reaches summaries and editors, and stays inside modal dialogs", async () => {
  const seen: unknown[] = [];
  const ids: Record<string, HostElement> = {};
  const reg = (k: string) => (n: HostElement) => (ids[k] = n);
  const { r } = setup(
    h(
      "div",
      null,
      h("input", { id: "first", ref: reg("first"), onFocus: () => seen.push("first") }),
      h("button", { id: "hid", hidden: true, ref: reg("hid"), onFocus: () => seen.push("hid") }, "H"),
      h(
        "details",
        { ref: reg("details") },
        h("summary", { ref: reg("summary"), onFocus: () => seen.push("summary") }, "S"),
        h("button", { id: "inside", ref: reg("inside"), onFocus: () => seen.push("inside") }, "I"),
      ),
      h("div", { contentEditable: true, ref: reg("editor"), onFocus: () => seen.push("editor") }),
    ),
  );
  await tick();
  const hid = ids.first.hid;
  const tab = async (shiftKey = false) => {
    r.dispatch({ t: "event", type: "keydown", key: "Tab", shiftKey, id: 0 });
    await new Promise((r) => setTimeout(r, 40));
  };
  await tab();
  expect(seen).toEqual(["first"]);
  // The hidden button and the closed details' contents are skipped; its summary and the editor aren't.
  await tab();
  expect(seen).toEqual(["first", "summary"]);
  await tab();
  expect(seen).toEqual(["first", "summary", "editor"]);
  await tab();
  expect(ids.first.isFocused()).toBe(true);

  // A modal dialog traps focus: page controls are no longer in the cycle.
  const { r: r2 } = setup(
    h(
      "div",
      null,
      h("button", { id: "page", ref: reg("page") }, "P"),
      h(
        "dialog",
        { open: true, ref: (n) => n && (n.isModal = true) },
        h("button", { id: "in-dialog", ref: reg("inDialog"), onFocus: () => seen.push("in-dialog") }, "D"),
      ),
    ),
  );
  await tick();
  if (ids.inDialog) {
    r2.dispatch({ t: "event", type: "keydown", key: "Tab", id: 0 });
    await tick();
    r2.dispatch({ t: "event", type: "keydown", key: "Tab", id: 0 });
    await tick();
    expect(ids.inDialog.isFocused()).toBe(true);
  }
});

test("submit buttons and Enter submit their form", async () => {
  const submits: unknown[] = [];
  let button!: HostElement, input!: HostElement, outside!: HostElement;
  const { r } = setup(
    h(
      "div",
      null,
      h(
        "form",
        { id: "f", onSubmit: (e) => (e.preventDefault(), submits.push("form")) },
        h("input", { ref: (n) => (input = n) }),
        h("button", { ref: (n) => (button = n) }, h("span", null, "Save")),
        h("button", { type: "button", onClick: () => submits.push("plain") }),
      ),
      h("button", { type: "submit", form: "f", ref: (n) => (outside = n) }),
    ),
  );
  await tick();
  r.dispatch({ t: "event", type: "click", id: button.kids![0].hid });
  r.dispatch({ t: "event", type: "click", id: outside.hid });
  r.dispatch({ t: "event", type: "keydown", key: "Enter", id: input.hid });
  r.dispatch({ t: "event", type: "keydown", key: "a", id: input.hid });
  r.dispatch({ t: "event", type: "click", id: button.parent!.kids![2].hid });
  expect(submits).toEqual(["form", "form", "form", "plain"]);
  expect(button.form).toBe(button.parent);
  expect(input.form).toBe(button.parent);
  expect(outside.form).toBe(button.parent);
  button.parent!.dispatchEvent(new Event("submit"));
  expect(submits).toEqual(["form", "form", "form", "plain", "form"]);
});

test("reset buttons and form.reset!() dispatch reset and restore defaults", async () => {
  const calls: unknown[] = [];
  let form!: HostElement, input!: HostElement, checkbox!: HostElement, select!: HostElement, cancel!: HostElement, disabledCancel!: HostElement, outside!: HostElement;
  const { r } = setup(
    h(
      "div",
      null,
      h(
        "form",
        { ref: (n) => (form = n), onReset: (e) => calls.push(["reset", e.target === form]) },
        h("input", { ref: (n) => (input = n), defaultValue: "initial" }),
        h("input", { ref: (n) => (checkbox = n), type: "checkbox", defaultChecked: true }),
        h(
          "select",
          { ref: (n) => (select = n) },
          h("option", { value: "a" }, "A"),
          h("option", { value: "b", defaultSelected: true }, "B"),
        ),
        h("button", { type: "reset", ref: (n) => (cancel = n), onClick: () => calls.push(["click"]) }, h("span", null, "Cancel")),
        h("button", { type: "reset", disabled: true, ref: (n) => (disabledCancel = n) }, "Nope"),
      ),
      h("button", { type: "reset", form: "missing", ref: (n) => (outside = n) }, "Orphan"),
    ),
  );
  await tick();
  const dirty = () => {
    input.value = "typed";
    checkbox.checked = false;
    select.value = "a";
  };
  dirty();
  // A targeted click on the button's label resets the form (after the click handlers).
  r.dispatch({ t: "event", type: "click", id: cancel.kids![0].hid });
  expect(calls).toEqual([["click"], ["reset", true]]);
  expect(input.value).toBe("initial");
  expect(checkbox.checked).toBe(true);
  expect(select.value).toBe("b");

  // A document-bundle click released on the button resets too (the bundle reaches DOM
  // listeners and the form default, not the button's React onClick).
  dirty();
  r.dispatch({ t: "event", type: "document", id: 0, target: cancel.hid, hit: cancel.hid, events: ["pointerup", "mouseup", "click"] });
  expect(calls).toEqual([["click"], ["reset", true], ["reset", true]]);
  expect(input.value).toBe("initial");

  // A canceled reset (a DOM listener preventing the default) leaves controls untouched,
  // and `form.reset!()` takes the same path.
  form.addEventListener("reset", testListener((e: TestEvent) => e.preventDefault()));
  dirty();
  form.reset!();
  expect(calls).toEqual([["click"], ["reset", true], ["reset", true], ["reset", true]]);
  expect(input.value).toBe("typed");
  expect(checkbox.checked).toBe(false);
  expect(select.value).toBe("a");

  // A disabled reset button and one naming no form do nothing.
  r.dispatch({ t: "event", type: "click", id: disabledCancel.hid });
  r.dispatch({ t: "event", type: "click", id: outside.hid });
  expect(calls).toHaveLength(4);
});

test("a document click released off a submit button does not submit", async () => {
  const submits: unknown[] = [];
  const targets: unknown[] = [];
  let form!: HostElement, button!: HostElement, span!: HostElement, outside!: HostElement;
  const { r } = setup(
    h(
      "form",
      { ref: (n) => (form = n), onSubmit: (e) => (e.preventDefault(), submits.push("submit")) },
      h("button", { ref: (n) => (button = n) }, h("span", { ref: (n) => (span = n) }, "Save")),
      h("div", { ref: (n) => (outside = n) }, "Elsewhere"),
    ),
  );
  await tick();
  form.addEventListener("click", testListener((e: TestEvent) => targets.push(e.target === button ? "button" : e.target === outside ? "outside" : e.target === form ? "form" : e.target.tag)));
  // The host's document bundle: `target` is the press box, `hit` where the release landed.
  const release = (target: HostElement, hit: HostElement | null) =>
    r.dispatch({ t: "event", type: "document", id: 0, target: target.hid, ...(hit ? { hit: hit.hid } : {}), events: ["pointerup", "mouseup", "click"] });

  // Dragged off the button onto a sibling in the form: the click targets their common
  // ancestor (the form), so the button neither submits nor is the click's target.
  release(button, outside);
  expect(submits).toEqual([]);
  expect(targets).toEqual(["form"]);

  // Released on the button itself, or on its padding from a press on its span: submits.
  release(button, button);
  release(span, button);
  expect(submits).toEqual(["submit", "submit"]);

  // No recorded release (an older host bundle): the press box stays the click target.
  release(button, null);
  expect(submits).toEqual(["submit", "submit", "submit"]);
});

test("a submit button with disabled=\"\" does not submit", async () => {
  const submits: unknown[] = [];
  let button!: HostElement, setDisabled!: (disabled: string | boolean) => void;
  function App() {
    const [d, setD] = useState<string | boolean>("");
    setDisabled = setD;
    return h(
      "form",
      { onSubmit: (e) => (e.preventDefault(), submits.push("submit")) },
      h("button", { disabled: d, ref: (n) => (button = n) }, "Go"),
    );
  }
  const { r } = setup(h(App));
  await tick();
  expect(button.hasAttribute("disabled")).toBe(true);
  r.dispatch({ t: "event", id: button.hid, type: "click" });
  r.dispatch({ t: "event", id: 0, type: "document", target: button.hid, events: ["click"] });
  expect(submits, "disabled=\"\" is disabled: neither a reported nor a document-fallback click submits").toEqual([]);

  setDisabled(false);
  await tick();
  r.dispatch({ t: "event", id: button.hid, type: "click" });
  expect(submits).toEqual(["submit"]);

  // A script writing the attribute disables it the same way.
  button.setAttribute("disabled", "");
  r.dispatch({ t: "event", id: button.hid, type: "click" });
  expect(submits).toEqual(["submit"]);
  button.removeAttribute("disabled");
  r.dispatch({ t: "event", id: button.hid, type: "click" });
  expect(submits).toEqual(["submit", "submit"]);
});

test("forms validate their controls before submitting", async () => {
  const events: unknown[] = [];
  let form!: HostElement, input!: HostElement, email!: HostElement, button!: HostElement;
  const { r } = setup(
    h(
      "form",
      { ref: (n) => (form = n), onSubmit: (e) => (e.preventDefault(), events.push("submit")) },
      h("input", { name: "title", required: true, minLength: 2, ref: (n) => (input = n), onInvalid: () => events.push("invalid title") }),
      h("input", { name: "mail", type: "email", ref: (n) => (email = n) }),
      h("button", { type: "submit", ref: (n) => (button = n) }, "Save"),
    ),
  );
  await tick();

  // form.elements is live, indexable by position and by name.
  expect(form.elements!.length).toBe(3);
  expect(form.elements![0]).toBe(input);
  expect(form.elements!.namedItem("title")).toBe(input);
  expect(form.elements!.mail).toBe(email);

  // An empty required control blocks the submit, hears `invalid` and takes focus.
  r.dispatch({ t: "event", type: "click", id: button.hid });
  expect(events).toEqual(["invalid title"]);
  expect(input.validity!.valueMissing).toBe(true);
  expect(input.validationMessage).toBe("Please fill out this field.");
  expect(r.activeElement()).toBe(input);
  expect(input.checkValidity!()).toBe(false);
  events.length = 0; // checkValidity fires `invalid` too, as in a browser

  // Too short and a bad email fail their own checks; both pass once fixed.
  input.value = "a";
  expect(input.validity!.tooShort).toBe(true);
  email.value = "not-an-email";
  expect(email.validity!.typeMismatch).toBe(true);
  expect(email.validationMessage).toBe("Please enter an email address.");
  input.value = "ab";
  email.value = "a@b.co";
  expect(input.checkValidity!()).toBe(true);
  expect(form.checkValidity!()).toBe(true);
  r.dispatch({ t: "event", type: "click", id: button.hid });
  expect(events).toEqual(["submit"]);

  // A custom message wins over the others until cleared.
  input.setCustomValidity!("Taken");
  expect(input.validity!.customError).toBe(true);
  expect(input.validationMessage).toBe("Taken");
  expect(input.checkValidity!()).toBe(false);
  input.setCustomValidity!("");
  expect(input.validity!.valid).toBe(true);

  // reportValidity focuses the first invalid control of the form.
  input.value = "";
  expect(form.reportValidity!()).toBe(false);
  expect(r.activeElement()).toBe(input);
});

test("file inputs expose fake-path values and File objects", async () => {
  const dir = await mkdtemp(join(tmpdir(), "gpuijs-file-input-"));
  try {
    const path = join(dir, "chosen.txt");
    await writeFile(path, "chosen");
    let input!: HostElement;
    setup(h("input", { type: "file", ref: (n) => (input = n) }));
    await tick();
    expect(input.value).toBe("");
    expect(input.files).toHaveLength(0);
    expect(input.files).toBe(input.files);
    expect(input.files?.item(0)).toBeNull();
    expect(input.selectionStart).toBeNull();
    expect(() => (input.value = "chosen.txt")).toThrow("only be programmatically set to the empty string");

    input._setFilePaths?.([path]);
    expect(input.value).toBe("C:\\fakepath\\chosen.txt");
    expect(input.files).toHaveLength(1);
    expect(input.files?.[0].name).toBe("chosen.txt");
    expect(input.files?.item(0)).toBe(input.files?.[0]);
    expect(await input.files?.[0].text()).toBe("chosen");

    input.value = "";
    expect(input.value).toBe("");
    expect(input.files).toHaveLength(0);
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});

test("host textarea resize gestures write the inline size", async () => {
  let area!: HostElement;
  const { r } = setup(h("textarea", { ref: (n) => (area = n) }));
  await tick();
  area.rect = { x: 0, y: 0, width: 100, height: 40 };
  r.dispatch({ t: "event", id: area.hid, type: "textarea-resize", dx: 25, dy: 10, resizeX: true, resizeY: true });
  expect(area.style.width).toBe("125px");
  expect(area.style.height).toBe("50px");
  area.rect = { x: 0, y: 0, width: 125, height: 50 };
  r.dispatch({ t: "event", id: area.hid, type: "textarea-resize", dx: -15, dy: 30, resizeX: true, resizeY: false });
  expect(area.style.width).toBe("110px");
  expect(area.style.height).toBe("50px");
});

test("showPicker sends the picker op for color, date, time and datetime-local inputs", async () => {
  for (const type of ["color", "date", "time", "datetime-local"]) {
    let input!: HostElement;
    const { sent } = setup(h("input", { type, ref: (n) => (input = n) }));
    await tick();
    (input as unknown as { showPicker(): void }).showPicker();
    await tick();
    expect(opsOf(sent)).toContainEqual({ picker: hostId(input) });
  }
  let plain!: HostElement;
  setup(h("input", { type: "text", ref: (n) => (plain = n) }));
  await tick();
  expect(() => (plain as unknown as { showPicker(): void }).showPicker()).toThrow(/does not support the picker/);
});

test("clicking a file input opens the native picker and selects its reply", async () => {
  const dir = await mkdtemp(join(tmpdir(), "gpuijs-file-picker-"));
  try {
    const path = join(dir, "photo.png");
    await writeFile(path, "png");
    const seen: string[] = [];
    let input!: HostElement;
    const { r, sent } = setup(h("input", {
      type: "file", accept: ".png,image/jpeg", multiple: true,
      ref: (n) => (input = n),
      onChange: () => seen.push("react-change"),
    }));
    await tick();
    input.addEventListener("input", () => seen.push("input"));
    input.addEventListener("change", () => seen.push("change"));

    r.dispatch({ t: "event", id: input.hid, type: "click" });
    const request = sent.find((frame) => frame.t === "dialog") as Extract<(typeof sent)[number], { t: "dialog" }> | undefined;
    const req = request?.req;
    expect(typeof req).toBe("number");
    expect(request).toMatchObject({
      kind: "open",
      options: {
        properties: ["openFile", "multiSelections"],
        filters: [{ name: "Accepted files", extensions: ["png", "jpg", "jpeg"] }],
      },
    });
    const [, , wired] = elementOp(opsOf(sent), "input");
    expect(wired.attrs).toMatchObject({ type: "file", accept: ".png,image/jpeg", multiple: "true", readonly: "" });

    r.dispatch({ t: "event", id: 0, type: "dialog", req, canceled: false, filePaths: [path] });
    expect(input.files).toHaveLength(1);
    expect(input.value).toBe("C:\\fakepath\\photo.png");
    expect(input.written).toBe("photo.png");
    expect(seen).toEqual(["react-change", "input", "change"]);
    expect(input.files?.[0] instanceof File).toBe(true);

    input._setFilePaths?.([path, path]);
    expect(input.value).toBe("C:\\fakepath\\photo.png");
    expect(input.written).toBe("2 files");
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});

test("color values normalize as #rrggbb and default to black", async () => {
  let input!: HostElement;
  const { sent } = setup(h("input", { type: "color", defaultValue: "red", ref: (n) => (input = n) }));
  await tick();
  expect(input.value).toBe("#000000");
  expect(elementOp(commitOps(sent[0]), "input")[2].value).toBe("#000000");
  input.value = "#AbC123";
  expect(input.value).toBe("#abc123");
  input.value = "blue";
  expect(input.value).toBe("#000000");
  input.value = "";
  expect(input.value).toBe("#000000");
});

test("number values sanitize script writes and typed intermediate input", async () => {
  let input!: HostElement;
  const { r } = setup(h("input", { type: "number", defaultValue: "04", ref: (n) => (input = n) }));
  await tick();
  expect(input.value, "valid spelling is preserved").toBe("04");
  input.value = "4.50";
  expect(input.value).toBe("4.50");
  input.value = "4.e2";
  expect(input.value).toBe("4.e2");
  for (const invalid of ["+4", " 4", "4 ", "abc", "1e", "1e+", "-", ".", "4.", "NaN", "Infinity", "0x10"]) {
    input.value = invalid;
    expect(input.value, invalid).toBe("");
  }

  r.dispatch({ t: "event", id: input.hid, type: "change", value: "1.", seq: 1 });
  expect(input.value, "a typed trailing decimal point reads as its integer").toBe("1");
  expect(input.validity!.badInput).toBe(false);
  r.dispatch({ t: "event", id: input.hid, type: "change", value: "1e", seq: 2 });
  expect(input.value, "an incomplete exponent has no numeric value").toBe("");
  expect(input.validity!.badInput).toBe(true);
  expect(input.validationMessage).toBe("Please enter a number.");
});

test("controlled number values sanitize before reading and reaching the host", async () => {
  let input!: HostElement;
  const { sent } = setup(h("input", { type: "number", value: "+4", ref: (n) => (input = n) }));
  await tick();
  expect(input.value).toBe("");
  const [, , props] = elementOp(opsOf(sent), "input");
  expect(props.value, "the host shows the sanitized value").toBe("");
});

test("number validation checks min, max and the step lattice", async () => {
  let input!: HostElement;
  setup(h("input", { type: "number", min: "1", max: "8", step: "2", ref: (n) => (input = n) }));
  await tick();
  input.value = "4";
  expect(input.validity!.stepMismatch).toBe(true);
  expect(input.validationMessage).toBe("Please enter a valid value. The two nearest valid values are 3 and 5.");
  expect(input.checkValidity!()).toBe(false);
  input.value = "7.5";
  expect(input.validationMessage, "only one lattice point remains below an off-lattice max").toBe("Please enter a valid value. The nearest valid value is 7.");
  input.value = "5";
  expect(input.validity!.valid).toBe(true);
  input.value = "0";
  expect(input.validity!.rangeUnderflow).toBe(true);
  input.value = "9";
  expect(input.validity!.rangeOverflow).toBe(true);

  input.setAttribute("step", "any");
  input.value = "4.25";
  expect(input.validity!.stepMismatch).toBe(false);
  input.setAttribute("step", "bogus");
  expect(input.validity!.stepMismatch, "an invalid step falls back to 1").toBe(true);
  input.value = "4";
  expect(input.validity!.stepMismatch).toBe(false);
});

test("validation reads controlled values, radio groups, select defaults and outside controls", async () => {
  const events: unknown[] = [];
  let form, input, select, outside, button, set;
  function App() {
    const [v, setV] = useState("");
    set = setV;
    return h(
      "div",
      null,
      h(
        "form",
        { id: "f", ref: (n) => (form = n), onSubmit: (e) => (e.preventDefault(), events.push("submit")) },
        h("input", { name: "title", required: true, value: v, onChange: () => {}, ref: (n) => (input = n) }),
        h("input", { name: "g", type: "radio", required: true, value: "a" }),
        h("input", { name: "g", type: "radio", value: "b", defaultChecked: true }),
        h(
          "select",
          { name: "s", required: true, ref: (n) => (select = n) },
          h("option", { value: "one" }, "One"),
          h("option", { value: "two" }, "Two"),
        ),
        h("button", { type: "submit", ref: (n) => (button = n) }, "Go"),
      ),
      h("input", { name: "out", required: true, form: "f", ref: (n) => (outside = n) }),
    );
  }
  const { r } = setup(h(App));
  await tick();

  // Radio group: one member checked validates the whole group; select defaults to its first option.
  expect(select!.value).toBe("one");
  expect(select!.validity!.valid).toBe(true);

  // The outside control belongs to the form: listed, and blocking while empty.
  expect([...form!.elements!].includes(outside)).toBe(true);
  r.dispatch({ t: "event", type: "click", id: button!.hid });
  expect(events).toEqual([]); // blocked: controlled input and outside input are both empty

  // A controlled update (a quick reply) is what validation reads afterwards.
  set!("hello");
  await tick();
  expect(input!.value).toBe("hello");
  expect(input!.validity!.valid).toBe(true);
  outside!.value = "x";
  r.dispatch({ t: "event", type: "click", id: button!.hid });
  expect(events).toEqual(["submit"]);
});

test("validation edge cases: detached controls, nameless radios, optgroups, unmatched select values", async () => {
  let form!: HostElement, select!: HostElement, detached!: HostElement, button!: HostElement;
  const events: unknown[] = [];
  const { r } = setup(
    h(
      "div",
      null,
      h(
        "form",
        { id: "f", ref: (n) => (form = n), onSubmit: (e) => (e.preventDefault(), events.push("submit")) },
        h("input", { name: "solo", type: "radio", required: true, defaultChecked: true }),
        h(
          "select",
          { name: "s", required: true, ref: (n) => (select = n) },
          h("optgroup", { label: "g" }, h("option", { value: "nested" }, "Nested")),
        ),
        h("button", { type: "submit", ref: (n) => (button = n) }, "Go"),
      ),
      h("input", { name: "out", form: "f", required: true, ref: (n) => (detached = n) }),
    ),
  );
  await tick();

  // A nameless checked radio satisfies only itself, and the optgroup's first option is the value.
  expect(select.value).toBe("nested");
  expect(form.checkValidity!()).toBe(false);
  r.dispatch({ t: "event", type: "click", id: button.hid });
  expect(events).toEqual([]);

  // A value no option has reads as no selection.
  select.value = "ghost";
  expect(select.value).toBe("");
  expect(select.validity!.valid).toBe(false);
  select.value = "nested";
  expect(select.value).toBe("nested");

  // The external control participates while connected.
  expect([...form.elements!!].includes(detached)).toBe(true);

  // A control removed from the document no longer validates with the form.
  r.render(
    h(
      "div",
      null,
      h(
        "form",
        { id: "f", ref: (n) => (form = n), onSubmit: (e) => (e.preventDefault(), events.push("submit")) },
        h("input", { name: "solo", type: "radio", required: true, defaultChecked: true }),
        h(
          "select",
          { name: "s", required: true, ref: (n) => (select = n) },
          h("optgroup", { label: "g" }, h("option", { value: "nested" }, "Nested")),
        ),
        h("button", { type: "submit", ref: (n) => (button = n) }, "Go"),
      ),
    ),
  );
  await tick();
  expect(form).toBeTruthy();
  expect([...form.elements!!].some((n) => n.props?.name === "out")).toBe(false);
  events.length = 0;
  r.dispatch({ t: "event", type: "click", id: button.hid });
  expect(events).toEqual(["submit"]);
});

test("indeterminate state follows browser checkbox, radio and progress rules", async () => {
  let checkbox!: HostElement, radioA!: HostElement, radioB!: HostElement, progress!: HostElement, text!: HostElement;
  const { r, sent } = setup(
    h(
      "form",
      null,
      h("input", { ref: (n) => (checkbox = n), type: "checkbox" }),
      h("input", { ref: (n) => (radioA = n), type: "radio", name: "indeterminate-unit" }),
      h("input", { ref: (n) => (radioB = n), type: "radio", name: "indeterminate-unit" }),
      h("input", { ref: (n) => (text = n), type: "text" }),
      h("progress", { ref: (n) => (progress = n) }),
    ),
  );
  await tick();

  checkbox.indeterminate = true;
  await tick();
  expect(checkbox.indeterminate).toBe(true);
  expect(checkbox.getAttribute("indeterminate")).toBe(null);
  expect(checkbox.matches(":indeterminate")).toBe(true);
  expect(lastSetProps(opsOf(sent), checkbox.hid)?.attrs?.indeterminate).toBe("");
  r.dispatch({ t: "event", type: "click", id: checkbox.hid });
  await tick();
  expect([checkbox.indeterminate, checkbox.checked, checkbox.matches(":indeterminate")]).toEqual([false, true, false]);

  // A canceled click restores both the checked flip and the indeterminate state it cleared.
  checkbox.checked = false;
  checkbox.indeterminate = true;
  checkbox.addEventListener("click", (event) => event.preventDefault(), { once: true });
  r.dispatch({ t: "event", type: "click", id: checkbox.hid });
  await tick();
  expect([checkbox.indeterminate, checkbox.checked, checkbox.matches(":indeterminate")]).toEqual([true, false, true]);

  expect([radioA.matches(":indeterminate"), radioB.matches(":indeterminate")]).toEqual([true, true]);
  radioA.checked = true;
  expect([radioA.matches(":indeterminate"), radioB.matches(":indeterminate")]).toEqual([false, false]);
  radioA.checked = false;
  expect([radioA.matches(":indeterminate"), radioB.matches(":indeterminate")]).toEqual([true, true]);
  // The property exists on every input but only checkbox uses it for `:indeterminate`.
  radioA.checked = true;
  radioA.indeterminate = true;
  text.indeterminate = true;
  expect([radioA.indeterminate, radioA.matches(":indeterminate"), text.indeterminate, text.matches(":indeterminate")]).toEqual([true, false, true, false]);
  radioA.checked = false;

  expect([progress.value, progress.matches(":indeterminate")]).toEqual([0, true]);
  progress.value = 0.5;
  expect([progress.getAttribute("value"), progress.value, progress.matches(":indeterminate")]).toEqual(["0.5", 0.5, false]);
  progress.removeAttribute("value");
  expect([progress.value, progress.matches(":indeterminate")]).toEqual([0, true]);
});

test("submit buttons without handlers still ask the host for clicks", async () => {
  const { sent } = setup(
    h("div", null, h("button", { type: "submit", form: "f" }), h("button", null), h("button", { type: "button" })),
  );
  await tick();
  const events = elementOps(commitOps(sent[0]), "button").map(([, , props]) => props.events ?? []);
  expect(events).toEqual([["click"], ["click"], []]);
});

test("clicking a label checks its radio, and a checkbox toggles itself", async () => {
  let level!: string, checked!: boolean;
  function Form() {
    const [l, setL] = useState("Primary");
    const [c, setC] = useState(false);
    [level, checked] = [l, c];
    return h(
      "form",
      null,
      ["Danger", "Primary"].map((key) =>
        h(
          "label",
          { key, htmlFor: `modal${key}` },
          h("span", null, h("input", { id: `modal${key}`, type: "radio", name: "level", className: "sr-only", checked: l === key, onChange: () => setL(key) }), h("span", { className: "box" })),
          key,
        ),
      ),
      h("label", null, h("input", { type: "checkbox", checked: c, onChange: (e) => setC(e.target.checked!) })),
    );
  }
  const { r } = setup(h(Form));
  await tick();
  const labels = r.body.kids![0].kids;
  const box = labels![0]!.kids![0]!.kids![1];
  const radio = labels![0]!.kids![0]!.kids![0];
  const checkbox = labels![2]!.kids![0];
  // A press on the dot no element listens to reaches `document`, from the dot.
  r.dispatch({ t: "event", type: "document", events: ["pointerup", "mouseup", "click"], id: 0, target: box.hid });
  await tick();
  expect<unknown>(level).toBe("Danger");
  expect(radio.checked).toBe(true);
  expect(radio.wired!.attrs!.checked).toBe("");
  expect(labels![1]!.kids![0]!.kids![0]!.checked).toBe(false);
  r.dispatch({ t: "event", type: "document", events: ["click"], id: 0, target: checkbox.hid });
  await tick();
  expect<unknown>(checked).toBe(true);
  r.dispatch({ t: "event", type: "document", events: ["click"], id: 0, target: checkbox.hid });
  await tick();
  expect<unknown>(checked).toBe(false);
  // A checked radio stays checked.
  r.dispatch({ t: "event", type: "document", events: ["click"], id: 0, target: radio.hid });
  await tick();
  expect<unknown>(level).toBe("Danger");
  // Labels and checkables report clicks themselves: their activation behavior exists even
  // when the page listens only for `change`.
  expect(labels![0]!.wired!.events).toContain("click");
  expect(radio.wired!.events).toContain("click");
  expect(checkbox.wired!.events).toContain("click");
  r.dispatch({ t: "event", type: "click", id: labels![1].hid });
  await tick();
  expect<unknown>(level).toBe("Primary");
});

test("selectionStart/End/direction reflect and drive the native selection", async () => {
  let input!: HostElement;
  const { r, sent } = setup(h("input", { ref: (n) => (input = n), defaultValue: "hello" }));
  await tick();
  const id = hostId(input);
  sent.length = 0;
  expect([input.selectionStart, input.selectionEnd, input.selectionDirection]).toEqual([0, 0, "none"]);

  input.setSelectionRange(1, 3);
  expect([input.selectionStart, input.selectionEnd, input.selectionDirection]).toEqual([1, 3, "forward"]);
  expect(sent.filter(isFrame("setselection"))).toEqual([{ t: "setselection", id, start: 1, end: 3, backward: false }]);

  input.selectionStart = 2;
  expect(input.selectionEnd).toBe(3);
  input.selectionEnd = 1;
  expect([input.selectionStart, input.selectionEnd], "an end before the start pulls the start to it").toEqual([1, 1]);

  input.setSelectionRange(1, 3, "backward");
  expect(input.selectionDirection).toBe("backward");
  expect(sent.filter(isFrame("setselection")).at(-1)).toMatchObject({ start: 1, end: 3, backward: true });

  input.select();
  expect([input.selectionStart, input.selectionEnd]).toEqual([0, 5]);

  // The host reports caret moves it made itself (clicks, keys), and reads follow.
  r.dispatch({ t: "event", id, type: "selection", selStart: 2, selEnd: 4, selDirection: "forward" });
  expect([input.selectionStart, input.selectionEnd, input.selectionDirection]).toEqual([2, 4, "forward"]);
  // …including the selection riding along with an edit's `change`.
  r.dispatch({ t: "event", id, type: "change", value: "hello!", seq: 1, selStart: 6, selEnd: 6, selDirection: "none" });
  expect([input.value, input.selectionStart]).toEqual(["hello!", 6]);

  input.setSelectionRange(3, 99);
  expect(input.selectionEnd, "clamped to the value's length").toBe(6);
  expect(() => input.setSelectionRange(0, 1, "sideways" as SelectionDirection)).toThrow();
});

test("selection APIs work on a textarea and count UTF-16 units", async () => {
  let area!: HostElement;
  const { sent } = setup(h("textarea", { ref: (n) => (area = n), defaultValue: "a😀b" }));
  await tick();
  sent.length = 0;
  area.select();
  // "a😀b" is 4 UTF-16 units (the emoji is a surrogate pair), as JS lengths count.
  expect(area.selectionEnd).toBe(4);
  expect(sent.filter(isFrame("setselection")).at(-1)).toMatchObject({ start: 0, end: 4 });
  area.setRangeText("é", 1, 3);
  expect(area.value).toBe("aéb");
});

test("setRangeText replaces the selection or a range, per selectMode, and drives the host", async () => {
  let input!: HostElement;
  const { sent } = setup(h("input", { ref: (n) => (input = n), defaultValue: "hello world" }));
  await tick();
  sent.length = 0;

  input.setSelectionRange(6, 11);
  input.setRangeText("there");
  expect(input.value).toBe("hello there");
  expect([input.selectionStart, input.selectionEnd], "preserve keeps the (shifted) selection").toEqual([6, 11]);

  input.setRangeText("all", 0, 5, "end");
  expect(input.value).toBe("all there");
  expect([input.selectionStart, input.selectionEnd, input.selectionDirection]).toEqual([3, 3, "none"]);

  input.setRangeText("X\nY", 0, 1, "start");
  expect(input.value, "newlines are stripped in a single-line field").toBe("XYll there");
  expect([input.selectionStart, input.selectionEnd]).toEqual([0, 0]);

  // The value commit reaches the host before the selection that goes with it.
  const valueAt = sent.findIndex((m) => m.t === "commit" && m.ops.some((op) => "set" in op && op.set[0] === input.hid && op.set[1].value === "XYll there"));
  const selAt = sent.findIndex((m) => m.t === "setselection" && m.start === 0 && m.end === 0);
  expect(valueAt).toBeGreaterThanOrEqual(0);
  expect(selAt).toBeGreaterThan(valueAt);

  // Modes and defaults: select selects the inserted text; an omitted range is the selection.
  input.setSelectionRange(0, 2);
  input.setRangeText("we");
  expect(input.value).toBe("well there");
  expect(input.selectionEnd).toBe(2);
  input.setRangeText("YOU", 5, 9, "select");
  expect([input.value, input.selectionStart, input.selectionEnd]).toEqual(["well YOUe", 5, 8]);
  expect(() => input.setRangeText("x", 3, 1)).toThrow();
});

test("setRangeText truncates to maxLength and refuses readonly/disabled fields", async () => {
  let capped!: HostElement, locked!: HostElement;
  setup(
    h(
      "div",
      null,
      h("input", { ref: (n) => (capped = n), defaultValue: "abc", maxLength: 5 }),
      h("input", { ref: (n) => (locked = n), defaultValue: "abc", readOnly: true }),
    ),
  );
  await tick();
  capped.setRangeText("defgh", 3, 3);
  expect(capped.value).toBe("abcde");
  let error: unknown;
  try {
    locked.setRangeText("x");
  } catch (e) {
    error = e;
  }
  expect(error instanceof Error ? error.name : undefined).toBe("InvalidStateError");
});

test("a selection set on a freshly mounted field rides after its mount commit", async () => {
  let input!: HostElement;
  const { sent } = setup(h("input", { ref: (n) => (input = n), defaultValue: "hello" }));
  await tick();
  const mountAt = sent.findIndex((m) => m.t === "commit" && m.ops.some((op) => "el" in op && op.el[0] === input.hid));
  expect(mountAt).toBeGreaterThanOrEqual(0);
  sent.length = 0;
  input.setRangeText("HELLO", 0, 5, "select");
  // The value commit precedes the selection write on the wire (the host defers a write
  // whose entity has not synced that commit yet, rather than clamping it to stale text).
  const valueAt = sent.findIndex((m) => m.t === "commit" && m.ops.some((op) => "set" in op && op.set[0] === input.hid && op.set[1].value === "HELLO"));
  const selAt = sent.findIndex((m) => m.t === "setselection" && m.start === 0 && m.end === 5);
  expect(valueAt).toBeGreaterThanOrEqual(0);
  expect(selAt).toBeGreaterThan(valueAt);
  expect([input.value, input.selectionStart, input.selectionEnd]).toEqual(["HELLO", 0, 5]);
});

test("a mixed-case Range input is a slider on both sides of the wire", async () => {
  let input!: HostElement;
  const { r, sent } = setup(h("input", { type: "Range", value: "30", min: "0", max: "100", ref: (n) => (input = n) }));
  await tick();
  expect(input.value).toBe("30");
  expect(input.selectionStart).toBeNull();
  sent.length = 0;
  r.dispatch({ t: "event", id: input.hid, type: "change", value: "42", seq: 1 });
  expect(input.value).toBe("42");
  await tick();
  // A range host step is written back as the field's value (as for lowercase `range`).
  expect(opsOf(sent).filter(isOp("set")).some(({ set }) => set[0] === input.hid && set[1].value === "42")).toBe(true);
});

test("mixed-case SUBMIT and Checkbox types keep their behavior", async () => {
  const submits: unknown[] = [];
  const changes: unknown[] = [];
  let button!: HostElement, box!: HostElement;
  const { r } = setup(
    h(
      "form",
      { onSubmit: (e) => (e.preventDefault(), submits.push("submit")) },
      h("button", { type: "SUBMIT", ref: (n) => (button = n) }, "Go"),
      h("input", { type: "Checkbox", ref: (n) => (box = n), onChange: (e) => changes.push(e.target.checked) }),
    ),
  );
  await tick();
  expect(button.wired!.events).toContain("click");
  r.dispatch({ t: "event", id: button.hid, type: "click" });
  expect(submits).toEqual(["submit"]);
  r.dispatch({ t: "event", id: box.hid, type: "click" });
  expect(box.checked).toBe(true);
  expect(changes).toEqual([true]);
});

test("number and range inputs expose stepUp and stepDown", async () => {
  let number!: HostElement, range!: HostElement, text!: HostElement;
  setup(
    h(
      "div",
      null,
      h("input", { type: "number", min: "1", max: "8", step: "2", ref: (n) => (number = n) }),
      h("input", { type: "range", min: "0", max: "10", step: "3", ref: (n) => (range = n) }),
      h("input", { type: "text", ref: (n) => (text = n) }),
    ),
  );
  await tick();

  number.stepUp!();
  expect(number.value, "an empty value first clamps into a positive min").toBe("1");
  number.stepUp!();
  expect(number.value, "then follows the min-based step lattice").toBe("3");
  number.stepUp!(3);
  expect(number.value, "clamped to the last lattice point before max").toBe("7");
  number.stepDown!(2);
  expect(number.value).toBe("3");
  number.value = "4";
  number.stepUp!();
  expect(number.value, "an off-lattice value first snaps upward").toBe("5");
  number.value = "4";
  number.stepDown!();
  expect(number.value, "or downward").toBe("3");
  number.value = "9";
  number.stepUp!();
  expect(number.value, "an aligned value past max does not step backwards").toBe("9");
  number.value = "10";
  number.stepUp!();
  expect(number.value, "a mismatched value consumes its upward snap first").toBe("7");

  range.stepUp!();
  expect(range.value, "a range steps from its snapped midpoint").toBe("9");
  range.stepDown!(2);
  expect(range.value).toBe("3");
  expect(() => text.stepUp!()).toThrow();
  try {
    text.stepUp!();
  } catch (error) {
    expect(error instanceof Error ? error.name : undefined).toBe("InvalidStateError");
  }
});

test("date inputs sanitize values, expose date accessors and step on the date lattice", async () => {
  let input!: HostElement;
  setup(h("input", { type: "date", min: "2024-01-10", max: "2024-01-20", step: "2", ref: (n) => (input = n) }));
  await tick();

  input.value = "2024-02-29";
  expect(input.value).toBe("2024-02-29");
  input.value = "2023-02-29";
  expect(input.value, "a nonexistent calendar date reads empty").toBe("");
  input.value = "2024-2-3";
  expect(input.value, "the strict yyyy-mm-dd form is required").toBe("");

  input.value = "2024-01-15";
  expect(input.valueAsNumber).toBe(Date.UTC(2024, 0, 15));
  expect(input.valueAsDate?.toISOString()).toBe("2024-01-15T00:00:00.000Z");
  input.valueAsNumber = Date.UTC(2024, 0, 20);
  expect(input.value).toBe("2024-01-20");
  input.valueAsNumber = Date.UTC(2024, 0, 20) + 86_399_999;
  expect(input.value, "timestamps floor to their UTC day").toBe("2024-01-20");
  input.valueAsDate = new Date(Date.UTC(2024, 1, 3));
  expect(input.value).toBe("2024-02-03");

  input.value = "2024-01-11";
  expect(input.validity!.stepMismatch, "the lattice starts at min").toBe(true);
  input.stepUp!();
  expect(input.value).toBe("2024-01-12");
  input.stepDown!(2);
  expect(input.value).toBe("2024-01-10");
  input.value = "2024-01-05";
  expect(input.validity!.rangeUnderflow).toBe(true);
  input.value = "2024-01-25";
  expect(input.validity!.rangeOverflow).toBe(true);

  input.removeAttribute("min");
  input.removeAttribute("max");
  input.removeAttribute("step");
  input.value = "";
  input.stepUp!();
  expect(input.value, "an empty date steps from the epoch").toBe("1970-01-02");
  input.value = "";
  input.stepDown!();
  expect(input.value).toBe("1969-12-31");
  input.setAttribute("step", "any");
  expect(() => input.stepUp!()).toThrow(/allowed value step/);
});

test("month, week, time and datetime-local inputs sanitize and step their values", async () => {
  let month!: HostElement, week!: HostElement, time!: HostElement, local!: HostElement;
  setup(
    h(
      "div",
      null,
      h("input", { type: "month", ref: (n) => (month = n) }),
      h("input", { type: "week", ref: (n) => (week = n) }),
      h("input", { type: "time", ref: (n) => (time = n) }),
      h("input", { type: "datetime-local", ref: (n) => (local = n) }),
    ),
  );
  await tick();

  month.value = "2024-02";
  expect(month.value).toBe("2024-02");
  expect(month.valueAsNumber).toBe(649);
  expect(month.valueAsDate?.toISOString()).toBe("2024-02-01T00:00:00.000Z");
  month.value = "2024-2";
  expect(month.value).toBe("");
  month.stepUp!();
  expect(month.value, "an empty month steps from the epoch").toBe("1970-02");

  week.value = "2020-W53";
  expect(week.value).toBe("2020-W53");
  expect(week.valueAsNumber).toBe(Date.UTC(2020, 11, 28));
  week.value = "2021-W53";
  expect(week.value, "2021 has no week 53").toBe("");
  week.stepUp!();
  expect(week.value, "an empty week steps to the week after the epoch week").toBe("1970-W02");
  week.value = "";
  week.stepDown!();
  expect(week.value).toBe("1970-W01");
  week.value = "2024-W01";
  week.stepUp!();
  expect(week.value).toBe("2024-W02");

  time.value = "23:59:59.999";
  expect(time.value).toBe("23:59:59.999");
  expect(time.valueAsNumber).toBe(86_399_999);
  time.value = "24:00";
  expect(time.value).toBe("");
  time.stepUp!();
  expect(time.value, "time defaults to a one-minute step").toBe("00:01");
  time.setAttribute("step", "1");
  time.value = "12:00";
  time.stepUp!();
  expect(time.value).toBe("12:00:01");
  time.valueAsNumber = -1;
  expect(time.value, "time-of-day conversion wraps around midnight").toBe("23:59:59.999");
  time.setAttribute("step", "any");
  expect(() => time.stepUp!()).toThrow(/allowed value step/);

  local.value = "2024-01-01 12:30";
  expect(local.value, "a space separator normalizes to T").toBe("2024-01-01T12:30");
  expect(local.valueAsNumber).toBe(Date.UTC(2024, 0, 1, 12, 30));
  expect(local.valueAsDate).toBe(null);
  local.value = "2023-02-29T12:00";
  expect(local.value).toBe("");
  local.value = "2024-01-01T12:30";
  local.stepUp!();
  expect(local.value).toBe("2024-01-01T12:31");
  local.stepDown!(2);
  expect(local.value).toBe("2024-01-01T12:29");

  month.setAttribute("min", "2024-02");
  month.setAttribute("max", "2024-10");
  month.setAttribute("step", "2");
  month.value = "2024-03";
  expect(month.validity!.stepMismatch, "months step on the min lattice").toBe(true);
  month.value = "2024-01";
  expect(month.validity!.rangeUnderflow).toBe(true);
  month.value = "2024-11";
  expect(month.validity!.rangeOverflow).toBe(true);
  month.value = "2024-04";
  expect(month.validity!.valid).toBe(true);
});

test("a range's value sanitizes (clamp, snap, midpoint) and host steps fire onInput and onChange", async () => {
  let input!: HostElement;
  const seen: unknown[] = [];
  const domSeen: unknown[] = [];
  const { r, sent } = setup(
    h("input", {
      ref: (n) => (input = n),
      type: "range",
      min: 0,
      max: 10,
      step: 3,
      defaultValue: 7,
      onChange: (e) => seen.push(["change", e.target.value]),
      onInput: (e) => seen.push(["input", e.target.value]),
    }),
  );
  await tick();
  expect(input.value, "7 snaps to the step grid").toBe("6");
  input.value = "200";
  expect(input.value, "clamped to the last lattice point inside max").toBe("9");
  input.value = "abc";
  expect(input.value, "an unparsable value is the snapped midpoint").toBe("6");
  expect(input.selectionStart, "a range has no text selection").toBe(null);
  expect(() => input.setSelectionRange(0, 1)).toThrow();

  input.addEventListener("input", testListener((e: TestEvent) => domSeen.push(e.target.value)));
  r.dispatch({ t: "event", id: input.hid, type: "change", value: "9", seq: 1 });
  expect(input.value).toBe("9");
  expect(seen).toEqual([
    ["change", "9"],
    ["input", "9"],
  ]);
  expect(domSeen, "DOM input listeners (Vue's v-model, Solid's onInput) hear the step").toEqual(["9"]);
  await tick();
  const sets = opsOf(sent).filter(isOp("set")).filter(({ set }) => set[0] === input.hid && set[1].value != null);
  expect(requireOp(sets.at(-1), "set")[1].value, "the stepped value is what the host is sent back").toBe("9");
});

test("a range with no value reads the snapped midpoint; step=any does not snap", async () => {
  let plain!: HostElement, any!: HostElement;
  setup(
    h(
      "div",
      null,
      h("input", { ref: (n) => (plain = n), type: "range", min: 10, max: 90, step: 5 }),
      h("input", { ref: (n) => (any = n), type: "range", min: 0, max: 10, step: "any" }),
    ),
  );
  await tick();
  expect(plain.value).toBe("50");
  any.value = "7.5";
  expect(any.value).toBe("7.5");
  any.value = "99";
  expect(any.value).toBe("10");
});

test("a password field's value and selection are the real text in JS (the host masks)", async () => {
  let input!: HostElement;
  const { sent } = setup(h("input", { ref: (n) => (input = n), type: "password", defaultValue: "secret" }));
  await tick();
  expect(input.value).toBe("secret");
  const [, , props] = elementOp(opsOf(sent), "input");
  expect(props.attrs?.type).toBe("password");
  expect(props.value, "the host receives the real value and masks only its display").toBe("secret");
  input.setSelectionRange(0, 6);
  expect([input.selectionStart, input.selectionEnd]).toEqual([0, 6]);
});

test("Vue-style submit listeners fire on a submit-button click and on Enter", async () => {
  // What Vue's `@submit` compiles to: an invoker added with `addEventListener` on the form.
  const { r } = setup(h("div", null));
  await tick();
  const form = r.createElement("form");
  const field = r.createElement("input");
  const button = r.createElement("button");
  form.appendChild(field);
  form.appendChild(button);
  r.body.appendChild(form);
  const calls: unknown[] = [];
  form.addEventListener("submit", (e) => (calls.push(["vue", e.target === form]), e.preventDefault()));
  await tick();

  r.dispatch({ t: "event", id: button.hid, type: "click" });
  expect(calls).toEqual([["vue", true]]);
  r.dispatch({ t: "event", id: field.hid, type: "keydown", key: "Enter" });
  expect(calls).toEqual([
    ["vue", true],
    ["vue", true],
  ]);

  // `form.requestSubmit!()` dispatches the same way.
  calls.length = 0;
  form.requestSubmit!();
  expect(calls).toEqual([["vue", true]]);
});

test("Solid-style submit handlers fire: $$submit delegation, the compiled listener, and onsubmit", async () => {
  // Solid's compiled `onSubmit` is an `addEventListener` (submit is not delegated); a
  // `$$submit` assignment is its delegated form. Both — and `onsubmit` — must fire.
  const { r } = setup(h("div", null));
  await tick();
  const calls: unknown[] = [];
  const make = (wire: (form: HostElement) => unknown) => {
    const form = r.createElement("form");
    const field = r.createElement("input");
    const button = r.createElement("button");
    form.appendChild(field);
    form.appendChild(button);
    r.body.appendChild(form);
    wire(form);
    return { form, field, button };
  };
  const delegated = make((form: HostElement) => (form.$$submit = () => calls.push("delegated")));
  const compiled = make((form: HostElement) => form.addEventListener("submit", () => calls.push("compiled")));
  const property = make((form: HostElement) => (form.onsubmit = () => calls.push("property")));
  await tick();

  for (const { field, button } of [delegated, compiled, property]) {
    r.dispatch({ t: "event", id: button.hid, type: "click" });
    r.dispatch({ t: "event", id: field.hid, type: "keydown", key: "Enter" });
  }
  expect(calls).toEqual(["delegated", "delegated", "compiled", "compiled", "property", "property"]);

  // A click the host reports as a document bundle (no element reported it) submits too.
  calls.length = 0;
  r.dispatch({ t: "event", id: 0, type: "document", target: delegated.button.hid, events: ["click"] });
  expect(calls).toEqual(["delegated"]);

  // And a script-dispatched submit reaches every form of handler.
  calls.length = 0;
  delegated.form.dispatchEvent(new Event("submit"));
  expect(calls).toEqual(["delegated"]);
});

test("a React-rendered form runs an assigned onsubmit and the lowercase onsubmit prop", async () => {
  const calls: unknown[] = [];
  let assigned!: HostElement, propForm!: HostElement, assignedButton!: HostElement, propButton!: HostElement;
  const assignedFn = (e: TestEvent) => (calls.push(["assigned", e.target === assigned, e.defaultPrevented]), false);
  const { r } = setup(
    h(
      "div",
      null,
      h(
        "form",
        {
          ref: (n) => (assigned = n),
          onSubmit: (e) => calls.push(["react", e.defaultPrevented]),
        },
        h("button", { ref: (n) => (assignedButton = n) }, "Go"),
      ),
      h(
        "form",
        {
          ref: (n) => (propForm = n),
          onsubmit: (e) => calls.push(["prop", e.target === propForm]),
        },
        h("button", { ref: (n) => (propButton = n) }, "Go"),
      ),
    ),
  );
  await tick();
  assigned.onsubmit = testListener(assignedFn);
  expect<unknown>(assigned.onsubmit).toBe(assignedFn);

  // The assigned IDL handler runs (returning false cancels, seeded into the React handler).
  r.dispatch({ t: "event", id: assignedButton.hid, type: "click" });
  expect(calls).toEqual([["assigned", true, false], ["react", true]]);

  // The lowercase prop spelling (non-React JSX) names the same handler, on click and
  // through a script-dispatched submit.
  calls.length = 0;
  r.dispatch({ t: "event", id: propButton.hid, type: "click" });
  propForm.dispatchEvent(new Event("submit"));
  expect(calls).toEqual([["prop", true], ["prop", true]]);
});

test("a real Vue app's @submit fires on click and Enter", async () => {
  const { r } = setup(h("div", null));
  await tick();
  const saved = { document: globalThis.document, window: globalThis.window, SVGElement: globalThis.SVGElement, Element: globalThis.Element };
  const doc = Object.assign(new EventTarget(), {
    createElement: (t: string) => r.createElement(t),
    createElementNS: (_ns: string, t: string) => r.createElement(t),
    createTextNode: (t: string) => r.createTextNode(t),
    createComment: (t: string) => r.createComment(t),
    createDocumentFragment: () => r.createDocumentFragment(),
    get body() {
      return r.body;
    },
    get documentElement() {
      return r.body.parent;
    },
    activeElement: r.body,
  });
  testGlobals.document = doc;
  testGlobals.window = globalThis;
  testGlobals.SVGElement ??= class {};
  testGlobals.Element ??= class {};
  try {
    const { createApp, h: vh } = await import("vue");
    const calls: unknown[] = [];
    const app = createApp({
      setup: () => () =>
        vh("form", { onSubmit: (e) => (calls.push((e.target as EventTarget & HostElement).tag), e.preventDefault()) }, [
          vh("input", null),
          vh("button", null, "Save"),
        ]),
    });
    app.mount(r.body as unknown as Element);
    await tick();
    const find = (n: HostElement, tag: string): HostElement | undefined => (n.tag === tag ? n : (n.kids ?? []).map((k) => find(k, tag)).find(Boolean));
    const button = find(r.body, "button")!;
    const field = find(r.body, "input")!;
    r.dispatch({ t: "event", id: button.hid, type: "click" });
    r.dispatch({ t: "event", id: field.hid, type: "keydown", key: "Enter" });
    expect(calls).toEqual(["form", "form"]);
    app.unmount();
  } finally {
    for (const [k, v] of Object.entries(saved)) v === undefined ? delete testGlobals[k] : (testGlobals[k] = v);
  }
});

test("clipboard events dispatch with a DataTransfer and answer the host", async () => {
  const seen: unknown[] = [];
  const { r, sent } = setup(
    h("input", {
      onPaste: (e) => seen.push(`paste ${e.clipboardData.getData("text/plain")}`),
      onCopy: (e) => {
        seen.push("copy");
        e.clipboardData.setData("text/plain", "rewritten");
        e.preventDefault();
      },
    }),
  );
  await tick();
  const [id, , wired] = elementOp(commitOps(sent[0]), "input");
  expect([...wired.events!].sort()).toEqual(["copy", "paste"]);
  sent.length = 0;

  // A paste the handler only reads answers uncanceled: the host inserts the text.
  r.dispatch({ t: "event", id, type: "paste", seq: 1, text: "pasted text" });
  expect(seen).toEqual(["paste pasted text"]);
  expect(sent.filter(isFrame("clipboard"))).toEqual([{ t: "clipboard", id, seq: 1, prevented: false }]);
  seen.length = 0;
  sent.length = 0;

  // A canceled copy with setData writes the override instead of the selection.
  r.dispatch({ t: "event", id, type: "copy", seq: 2, text: "selected" });
  expect(seen).toEqual(["copy"]);
  expect(sent.filter(isFrame("clipboard"))).toEqual([{ t: "clipboard", id, seq: 2, prevented: true, text: "rewritten" }]);
});

test("a paste's clipboardData is read-only, a copy's writable", async () => {
  const seen: unknown[] = [];
  const { r, sent } = setup(
    h("input", {
      onPaste: (e) => {
        e.clipboardData.setData("text/plain", "sneaky");
        seen.push(e.clipboardData.getData("text/plain"));
      },
    }),
  );
  await tick();
  const [id] = elementOp(commitOps(sent[0]), "input");
  r.dispatch({ t: "event", id, type: "paste", seq: 1, text: "original" });
  // Writes to a paste's transfer are ignored, as in a browser: the original text reads back.
  expect(seen).toEqual(["original"]);
});
