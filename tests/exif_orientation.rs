fn jpeg_with_orientation(orientation: u8) -> Vec<u8> {
    let image = image::ImageBuffer::from_fn(2, 1, |x, _| {
        if x == 0 { image::Rgb([255u8, 0, 0]) } else { image::Rgb([0u8, 255, 0]) }
    });
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new(&mut jpeg)
        .encode_image(&image)
        .unwrap();

    // TIFF data, little endian: one IFD entry for orientation (tag 0x0112).
    let mut tiff = Vec::new();
    tiff.extend_from_slice(b"II*\0");
    tiff.extend_from_slice(&8u32.to_le_bytes());
    tiff.extend_from_slice(&1u16.to_le_bytes());
    tiff.extend_from_slice(&0x0112u16.to_le_bytes());
    tiff.extend_from_slice(&3u16.to_le_bytes());
    tiff.extend_from_slice(&1u32.to_le_bytes());
    tiff.extend_from_slice(&(orientation as u16).to_le_bytes());
    tiff.extend_from_slice(&0u16.to_le_bytes());
    tiff.extend_from_slice(&0u32.to_le_bytes());

    let mut payload = b"Exif\0\0".to_vec();
    payload.extend_from_slice(&tiff);
    let len = (payload.len() + 2) as u16;
    let mut oriented = jpeg[..2].to_vec();
    oriented.extend_from_slice(&[0xff, 0xe1]);
    oriented.extend_from_slice(&len.to_be_bytes());
    oriented.extend_from_slice(&payload);
    oriented.extend_from_slice(&jpeg[2..]);
    oriented
}

#[gpui::test]
fn raster_images_apply_exif_orientation(cx: &mut gpui::TestAppContext) {
    let jpeg = jpeg_with_orientation(6);
    let renderer = cx.app.borrow().svg_renderer();
    let image = gpui::Image::from_bytes(gpui::ImageFormat::Jpeg, jpeg)
        .to_image_data(renderer)
        .unwrap();
    let size = image.size(0);
    assert_eq!((usize::from(size.width), usize::from(size.height)), (1, 2));
    let pixels = image.as_bytes(0).unwrap();
    assert_eq!(pixels.len(), 8);
    // BGRA, top then bottom: the stored left red pixel rotates clockwise to the top.
    assert!(pixels[2] > pixels[0] && pixels[2] > pixels[1], "top pixel is red: {pixels:?}");
    assert!(pixels[5] > pixels[4] && pixels[5] > pixels[6], "bottom pixel is green: {pixels:?}");
}
