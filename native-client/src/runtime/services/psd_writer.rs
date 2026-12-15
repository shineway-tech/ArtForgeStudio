use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum PsdTextAlign {
    Left,
    Center,
    Right,
}

impl PsdTextAlign {
    fn photoshop_justification(self) -> i32 {
        match self {
            Self::Left => 0,
            Self::Right => 1,
            Self::Center => 2,
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct PsdTextSpec {
    pub(super) text: String,
    pub(super) font_size_px: f64,
    pub(super) color_rgb: [u8; 3],
    pub(super) bold: bool,
    pub(super) align: PsdTextAlign,
}

#[derive(Clone, Debug)]
pub(super) enum PsdNode {
    Pixel {
        name: String,
        left: i32,
        top: i32,
        image: image::RgbaImage,
        visible: bool,
        opacity: u8,
    },
    Text {
        name: String,
        left: i32,
        top: i32,
        width: u32,
        height: u32,
        spec: PsdTextSpec,
        /// Optional crisp rasterized fallback pixels (e.g. extracted original pixels)
        /// so viewers that don't re-render `TySh` show the exact text immediately.
        raster_preview: Option<image::RgbaImage>,
        visible: bool,
        opacity: u8,
    },
    Group {
        name: String,
        open: bool,
        visible: bool,
        /// Children in bottom-to-top stacking order (index 0 at bottom, last on top).
        children: Vec<PsdNode>,
    },
}

struct FlatPsdRecord {
    name: String,
    top: i32,
    left: i32,
    bottom: i32,
    right: i32,
    blend_key: [u8; 4],
    opacity: u8,
    visible: bool,
    layer_id: u32,
    section_divider: Option<u32>,
    text_spec: Option<PsdTextSpec>,
    /// Channel order: (-1 Alpha, 0 R, 1 G, 2 B)
    channels: Vec<(i16, Vec<u8>)>,
}

/// Encodes a complete, Photoshop-compatible 8-bit RGB `.psd` document (8BPS v1) with:
/// - Hierarchical Layer Groups (`lsct` open/closed folders + `</Layer group>` dividers)
/// - Full Unicode (`luni`) layer names (Chinese / English)
/// - Real editable Photoshop Text Layers (`TySh` with `TxLr` + `EngineData` + `warp`)
/// - PackBits RLE compressed per-layer RGBA channels
/// - PackBits RLE flattened RGB composite image (Section 5) for instant OS thumbnails & viewers.
///
/// `nodes` are ordered bottom-to-top (index 0 is the lowest layer, e.g. clean background).
pub(super) fn encode_layered_psd(
    canvas_width: u32,
    canvas_height: u32,
    nodes: &[PsdNode],
) -> Result<Vec<u8>> {
    anyhow::ensure!(
        canvas_width >= 1 && canvas_height >= 1 && canvas_width <= 30_000 && canvas_height <= 30_000,
        "PSD 画布尺寸超出标准范围 ({canvas_width}x{canvas_height})"
    );

    let mut records = Vec::<FlatPsdRecord>::new();
    let mut next_layer_id = 1_u32;
    let mut composite = image::RgbaImage::from_pixel(canvas_width, canvas_height, image::Rgba([0, 0, 0, 255]));

    for node in nodes {
        flatten_psd_node(
            node,
            true,
            canvas_width,
            canvas_height,
            &mut next_layer_id,
            &mut records,
            &mut composite,
        );
    }

    if records.is_empty() {
        let blank = image::RgbaImage::from_pixel(canvas_width, canvas_height, image::Rgba([0, 0, 0, 255]));
        let channels = encode_rgba_channels_packbits(&blank);
        records.push(FlatPsdRecord {
            name: "Background".to_string(),
            top: 0,
            left: 0,
            bottom: canvas_height as i32,
            right: canvas_width as i32,
            blend_key: *b"norm",
            opacity: 255,
            visible: true,
            layer_id: 1,
            section_divider: None,
            text_spec: None,
            channels,
        });
    }

    anyhow::ensure!(records.len() <= i16::MAX as usize, "PSD 图层数量超出上限");

    let mut out = Vec::<u8>::with_capacity(256 * 1024);

    // 1. File Header Section (26 bytes)
    out.extend_from_slice(b"8BPS");
    write_u16(&mut out, 1); // Version 1 (PSD)
    out.extend_from_slice(&[0_u8; 6]); // Reserved
    write_u16(&mut out, 3); // Channels: RGB
    write_u32(&mut out, canvas_height);
    write_u32(&mut out, canvas_width);
    write_u16(&mut out, 8); // Bits per channel
    write_u16(&mut out, 3); // Color mode: RGB

    // 2. Color Mode Data Section (empty for RGB)
    write_u32(&mut out, 0);

    // 3. Image Resources Section (ResolutionInfo 0x03ED = 72 DPI so TySh 1pt == 1px)
    let resources = build_resolution_image_resources();
    write_u32(&mut out, resources.len() as u32);
    out.extend_from_slice(&resources);

    // 4. Layer and Mask Information Section
    let mut layer_info = Vec::<u8>::with_capacity(128 * 1024);
    write_i16(&mut layer_info, records.len() as i16);

    for record in &records {
        write_i32(&mut layer_info, record.top);
        write_i32(&mut layer_info, record.left);
        write_i32(&mut layer_info, record.bottom);
        write_i32(&mut layer_info, record.right);
        write_u16(&mut layer_info, record.channels.len() as u16);
        for (ch_id, ch_data) in &record.channels {
            write_i16(&mut layer_info, *ch_id);
            write_u32(&mut layer_info, ch_data.len() as u32);
        }
        layer_info.extend_from_slice(b"8BIM");
        layer_info.extend_from_slice(&record.blend_key);
        layer_info.push(record.opacity);
        layer_info.push(0); // clipping: base
        let mut flags = 0_u8;
        if !record.visible {
            flags |= 0x02;
        }
        if record.section_divider.is_some() {
            flags |= 0x18;
        }
        layer_info.push(flags);
        layer_info.push(0); // filler

        let extra = build_layer_extra_data(record);
        write_u32(&mut layer_info, extra.len() as u32);
        layer_info.extend_from_slice(&extra);
    }

    for record in &records {
        for (_, ch_data) in &record.channels {
            layer_info.extend_from_slice(ch_data);
        }
    }

    // Layer info length MUST be rounded up to an even byte boundary
    if layer_info.len() % 2 == 1 {
        layer_info.push(0);
    }

    let global_mask_len = 0_u32;
    let layer_and_mask_len = 4_u32 + layer_info.len() as u32 + 4_u32 + global_mask_len;
    write_u32(&mut out, layer_and_mask_len);
    write_u32(&mut out, layer_info.len() as u32);
    out.extend_from_slice(&layer_info);
    write_u32(&mut out, global_mask_len);

    // 5. Merged Composite Image Data Section (3 channels RGB, PackBits RLE)
    encode_composite_rgb_packbits(&mut out, &composite);

    Ok(out)
}

fn flatten_psd_node(
    node: &PsdNode,
    parent_visible: bool,
    canvas_w: u32,
    canvas_h: u32,
    next_layer_id: &mut u32,
    out: &mut Vec<FlatPsdRecord>,
    composite: &mut image::RgbaImage,
) {
    match node {
        PsdNode::Pixel {
            name,
            left,
            top,
            image,
            visible,
            opacity,
        } => {
            let w = image.width();
            let h = image.height();
            if w == 0 || h == 0 {
                return;
            }
            let effective_visible = parent_visible && *visible;
            if effective_visible && *opacity > 0 {
                alpha_composite_over(composite, image, *left, *top, *opacity);
            }
            let channels = encode_rgba_channels_packbits(image);
            let id = *next_layer_id;
            *next_layer_id += 1;
            out.push(FlatPsdRecord {
                name: name.clone(),
                top: *top,
                left: *left,
                bottom: top.saturating_add(h as i32),
                right: left.saturating_add(w as i32),
                blend_key: *b"norm",
                opacity: *opacity,
                visible: *visible,
                layer_id: id,
                section_divider: None,
                text_spec: None,
                channels,
            });
        }
        PsdNode::Text {
            name,
            left,
            top,
            width,
            height,
            spec,
            raster_preview,
            visible,
            opacity,
        } => {
            let w = (*width).max(1);
            let h = (*height).max(1);
            let raster = match raster_preview {
                Some(img) if img.width() > 0 && img.height() > 0 => img.clone(),
                _ => image::RgbaImage::new(w, h),
            };
            let rw = raster.width();
            let rh = raster.height();
            let effective_visible = parent_visible && *visible;
            if effective_visible && *opacity > 0 {
                alpha_composite_over(composite, &raster, *left, *top, *opacity);
            }
            let channels = encode_rgba_channels_packbits(&raster);
            let id = *next_layer_id;
            *next_layer_id += 1;
            out.push(FlatPsdRecord {
                name: name.clone(),
                top: *top,
                left: *left,
                bottom: top.saturating_add(rh as i32),
                right: left.saturating_add(rw as i32),
                blend_key: *b"norm",
                opacity: *opacity,
                visible: *visible,
                layer_id: id,
                section_divider: None,
                text_spec: Some(spec.clone()),
                channels,
            });
        }
        PsdNode::Group {
            name,
            open,
            visible,
            children,
        } => {
            // PSD stores layer groups bottom-to-top:
            //   1. Closing bounding divider (`</Layer group>`, lsct = 3) FIRST (at bottom)
            //   2. Children (bottom-to-top)
            //   3. Opening folder header (`name`, lsct = 1 open / 2 closed) LAST (at top)
            let divider_id = *next_layer_id;
            *next_layer_id += 1;
            out.push(FlatPsdRecord {
                name: "</Layer group>".to_string(),
                top: 0,
                left: 0,
                bottom: 0,
                right: 0,
                blend_key: *b"norm",
                opacity: 255,
                visible: true,
                layer_id: divider_id,
                section_divider: Some(3),
                text_spec: None,
                channels: empty_rgba_channels(),
            });

            let group_visible = parent_visible && *visible;
            for child in children {
                flatten_psd_node(
                    child,
                    group_visible,
                    canvas_w,
                    canvas_h,
                    next_layer_id,
                    out,
                    composite,
                );
            }

            let header_id = *next_layer_id;
            *next_layer_id += 1;
            out.push(FlatPsdRecord {
                name: name.clone(),
                top: 0,
                left: 0,
                bottom: 0,
                right: 0,
                blend_key: *b"pass",
                opacity: 255,
                visible: *visible,
                layer_id: header_id,
                section_divider: Some(if *open { 1 } else { 2 }),
                text_spec: None,
                channels: empty_rgba_channels(),
            });
        }
    }
}

fn empty_rgba_channels() -> Vec<(i16, Vec<u8>)> {
    vec![
        (-1, vec![0, 0]),
        (0, vec![0, 0]),
        (1, vec![0, 0]),
        (2, vec![0, 0]),
    ]
}

fn alpha_composite_over(
    dst: &mut image::RgbaImage,
    src: &image::RgbaImage,
    offset_x: i32,
    offset_y: i32,
    layer_opacity: u8,
) {
    let cw = dst.width() as i32;
    let ch = dst.height() as i32;
    let op_scale = layer_opacity as f32 / 255.0;
    for (sx, sy, px) in src.enumerate_pixels() {
        let tx = offset_x.saturating_add(sx as i32);
        let ty = offset_y.saturating_add(sy as i32);
        if tx < 0 || ty < 0 || tx >= cw || ty >= ch {
            continue;
        }
        let sa = (px[3] as f32 / 255.0) * op_scale;
        if sa <= 0.001 {
            continue;
        }
        let d = dst.get_pixel_mut(tx as u32, ty as u32);
        if sa >= 0.999 {
            d[0] = px[0];
            d[1] = px[1];
            d[2] = px[2];
            d[3] = 255;
        } else {
            let inv = 1.0 - sa;
            d[0] = (px[0] as f32 * sa + d[0] as f32 * inv).round().clamp(0.0, 255.0) as u8;
            d[1] = (px[1] as f32 * sa + d[1] as f32 * inv).round().clamp(0.0, 255.0) as u8;
            d[2] = (px[2] as f32 * sa + d[2] as f32 * inv).round().clamp(0.0, 255.0) as u8;
            d[3] = 255;
        }
    }
}

fn build_resolution_image_resources() -> Vec<u8> {
    let mut buf = Vec::with_capacity(32);
    buf.extend_from_slice(b"8BIM");
    write_u16(&mut buf, 0x03ED); // ResolutionInfo
    write_u16(&mut buf, 0); // Empty Pascal name (2-byte aligned)
    write_u32(&mut buf, 16); // Data length
    write_u32(&mut buf, 72 << 16); // hRes = 72.0 fixed 16.16
    write_u16(&mut buf, 1); // pixels per inch
    write_u16(&mut buf, 2); // width in cm
    write_u32(&mut buf, 72 << 16); // vRes = 72.0 fixed 16.16
    write_u16(&mut buf, 1); // pixels per inch
    write_u16(&mut buf, 2); // height in cm
    buf
}

fn build_layer_extra_data(record: &FlatPsdRecord) -> Vec<u8> {
    let mut extra = Vec::with_capacity(256);
    // Layer mask data: empty
    write_u32(&mut extra, 0);
    // Layer blending ranges: empty
    write_u32(&mut extra, 0);

    // Layer name: Pascal string (ASCII-safe fallback, padded to multiple of 4 bytes)
    let ascii_name: String = record
        .name
        .chars()
        .map(|c| if c.is_ascii() && !c.is_ascii_control() { c } else { '_' })
        .take(255)
        .collect();
    let pascal_bytes = ascii_name.as_bytes();
    extra.push(pascal_bytes.len() as u8);
    extra.extend_from_slice(pascal_bytes);
    let pad = (4 - ((1 + pascal_bytes.len()) % 4)) % 4;
    extra.resize(extra.len() + pad, 0);

    // Additional Layer Information: luni (UTF-16BE Unicode layer name)
    let mut luni = Vec::with_capacity(4 + record.name.len() * 2);
    let utf16: Vec<u16> = record.name.encode_utf16().collect();
    write_u32(&mut luni, utf16.len() as u32);
    for unit in utf16 {
        write_u16(&mut luni, unit);
    }
    write_tagged_block(&mut extra, b"luni", &luni);

    // Additional Layer Information: lyid (unique layer ID)
    let mut lyid = Vec::with_capacity(4);
    write_u32(&mut lyid, record.layer_id);
    write_tagged_block(&mut extra, b"lyid", &lyid);

    // Additional Layer Information: lsct (Layer Section Divider for groups)
    if let Some(sec_type) = record.section_divider {
        let mut lsct = Vec::with_capacity(12);
        write_u32(&mut lsct, sec_type);
        if sec_type == 1 || sec_type == 2 {
            lsct.extend_from_slice(b"8BIM");
            lsct.extend_from_slice(b"pass");
        }
        write_tagged_block(&mut extra, b"lsct", &lsct);
    }

    // Additional Layer Information: TySh (Editable Photoshop Text Layer)
    if let Some(spec) = &record.text_spec {
        let w = (record.right - record.left).max(1) as f64;
        let h = (record.bottom - record.top).max(1) as f64;
        let tysh = build_tysh_block(record.left as f64, record.top as f64, w, h, spec);
        write_tagged_block(&mut extra, b"TySh", &tysh);
    }

    extra
}

fn write_tagged_block(dst: &mut Vec<u8>, key: &[u8; 4], data: &[u8]) {
    dst.extend_from_slice(b"8BIM");
    dst.extend_from_slice(key);
    let padded_len = (data.len() + 3) & !3;
    write_u32(dst, padded_len as u32);
    dst.extend_from_slice(data);
    dst.resize(dst.len() + (padded_len - data.len()), 0);
}

/// Builds a valid Adobe Photoshop `TySh` Type Tool Object Setting block so Photoshop
/// opens the layer as a genuine editable text layer at `(left, top)` with exact size,
/// font, bold flag, alignment, and RGB fill color.
fn build_tysh_block(left: f64, top: f64, width: f64, height: f64, spec: &PsdTextSpec) -> Vec<u8> {
    let clean_text = if spec.text.is_empty() { " " } else { spec.text.as_str() };
    let font_size = spec.font_size_px.clamp(8.0, 240.0);
    let leading = (font_size * 1.2).max(10.0);
    let r = spec.color_rgb[0] as f64 / 255.0;
    let g = spec.color_rgb[1] as f64 / 255.0;
    let b = spec.color_rgb[2] as f64 / 255.0;
    let justification = spec.align.photoshop_justification();
    let faux_bold = if spec.bold { "true" } else { "false" };

    // Run length in UTF-16 code units including trailing `\r`
    let text_with_cr = format!("{clean_text}\r");
    let run_len = text_with_cr.encode_utf16().count();

    let mut out = Vec::<u8>::with_capacity(4096);
    // Version = 1
    write_u16(&mut out, 1);
    // 2D affine transform: [xx, xy, yx, yy, tx, ty]
    // Place paragraph box origin directly at (left, top)
    for val in [1.0_f64, 0.0, 0.0, 1.0, left, top] {
        write_f64(&mut out, val);
    }

    // Text data version = 50, Descriptor version = 16
    write_u16(&mut out, 50);
    write_u32(&mut out, 16);

    // Descriptor: TxLr
    write_desc_header(&mut out, "", "TxLr", 8);

    // 1. Txt  (TEXT)
    write_desc_key(&mut out, "Txt ");
    out.extend_from_slice(b"TEXT");
    write_unicode_string_with_null(&mut out, clean_text);

    // 2. textGridding (enum)
    write_desc_key(&mut out, "textGridding");
    out.extend_from_slice(b"enum");
    write_desc_key(&mut out, "textGridding");
    write_desc_key(&mut out, "None");

    // 3. Ornt (enum)
    write_desc_key(&mut out, "Ornt");
    out.extend_from_slice(b"enum");
    write_desc_key(&mut out, "Ornt");
    write_desc_key(&mut out, "Hrzn");

    // 4. AntA (enum)
    write_desc_key(&mut out, "AntA");
    out.extend_from_slice(b"enum");
    write_desc_key(&mut out, "Annt");
    write_desc_key(&mut out, "antiAliasSharp");

    // 5. bounds (Objc)
    write_desc_key(&mut out, "bounds");
    out.extend_from_slice(b"Objc");
    write_bounds_descriptor(&mut out, "bounds", 0.0, 0.0, width, height);

    // 6. boundingBox (Objc)
    write_desc_key(&mut out, "boundingBox");
    out.extend_from_slice(b"Objc");
    write_bounds_descriptor(&mut out, "boundingBox", 0.0, 0.0, width, height);

    // 7. TextIndex (long)
    write_desc_key(&mut out, "TextIndex");
    out.extend_from_slice(b"long");
    write_i32(&mut out, 0);

    // 8. EngineData (tdta)
    let engine_data = build_engine_data_bytes(
        &text_with_cr,
        run_len,
        font_size,
        leading,
        faux_bold,
        justification,
        r,
        g,
        b,
        width,
        height,
    );
    write_desc_key(&mut out, "EngineData");
    out.extend_from_slice(b"tdta");
    write_u32(&mut out, engine_data.len() as u32);
    out.extend_from_slice(&engine_data);

    // Warp data: Version = 1, Descriptor version = 16
    write_u16(&mut out, 1);
    write_u32(&mut out, 16);
    write_desc_header(&mut out, "", "warp", 5);

    write_desc_key(&mut out, "warpStyle");
    out.extend_from_slice(b"enum");
    write_desc_key(&mut out, "warpStyle");
    write_desc_key(&mut out, "warpNone");

    write_desc_key(&mut out, "warpValue");
    out.extend_from_slice(b"doub");
    write_f64(&mut out, 0.0);

    write_desc_key(&mut out, "warpPerspective");
    out.extend_from_slice(b"doub");
    write_f64(&mut out, 0.0);

    write_desc_key(&mut out, "warpPerspectiveOther");
    out.extend_from_slice(b"doub");
    write_f64(&mut out, 0.0);

    write_desc_key(&mut out, "warpRotate");
    out.extend_from_slice(b"enum");
    write_desc_key(&mut out, "Ornt");
    write_desc_key(&mut out, "Hrzn");

    // Final 4x f64 bounds (left, top, right, bottom)
    for val in [0.0_f64, 0.0, width, height] {
        write_f64(&mut out, val);
    }

    out
}

#[allow(clippy::too_many_arguments)]
fn build_engine_data_bytes(
    text_with_cr: &str,
    run_len: usize,
    font_size: f64,
    leading: f64,
    faux_bold: &str,
    justification: i32,
    r: f64,
    g: f64,
    b: f64,
    width: f64,
    height: f64,
) -> Vec<u8> {
    let mut out = Vec::<u8>::with_capacity(2048);
    out.extend_from_slice(b"\n<<\n\t/EngineDict\n\t<<\n\t\t/Editor\n\t\t<<\n\t\t\t/Text (");
    push_cos_utf16be_string(&mut out, text_with_cr);
    out.extend_from_slice(b")\n\t\t>>\n");

    let mid = format!(
        "\t\t/ParagraphRun\n\t\t<<\n\t\t\t/DefaultRunData\n\t\t\t<<\n\t\t\t\t/ParagraphSheet\n\t\t\t\t<<\n\t\t\t\t\t/DefaultStyleSheet 0\n\t\t\t\t\t/Properties << >>\n\t\t\t\t>>\n\t\t\t\t/Adjustments\n\t\t\t\t<<\n\t\t\t\t\t/Axis [ 1.0 0.0 1.0 ]\n\t\t\t\t\t/XY [ 0.0 0.0 ]\n\t\t\t\t>>\n\t\t\t>>\n\t\t\t/RunArray [\n\t\t\t<<\n\t\t\t\t/ParagraphSheet\n\t\t\t\t<<\n\t\t\t\t\t/DefaultStyleSheet 0\n\t\t\t\t\t/Properties\n\t\t\t\t\t<<\n\t\t\t\t\t\t/Justification {justification}\n\t\t\t\t\t\t/FirstLineIndent 0.0\n\t\t\t\t\t\t/StartIndent 0.0\n\t\t\t\t\t\t/EndIndent 0.0\n\t\t\t\t\t\t/SpaceBefore 0.0\n\t\t\t\t\t\t/SpaceAfter 0.0\n\t\t\t\t\t\t/AutoHyphenate true\n\t\t\t\t\t\t/AutoLeading 1.2\n\t\t\t\t\t\t/LeadingType 0\n\t\t\t\t\t>>\n\t\t\t\t>>\n\t\t\t\t/Adjustments\n\t\t\t\t<<\n\t\t\t\t\t/Axis [ 1.0 0.0 1.0 ]\n\t\t\t\t\t/XY [ 0.0 0.0 ]\n\t\t\t\t>>\n\t\t\t>>\n\t\t\t]\n\t\t\t/RunLengthArray [ {run_len} ]\n\t\t\t/IsJoinable 1\n\t\t>>\n\t\t/StyleRun\n\t\t<<\n\t\t\t/DefaultRunData\n\t\t\t<<\n\t\t\t\t/StyleSheet\n\t\t\t\t<<\n\t\t\t\t\t/StyleSheetData << >>\n\t\t\t\t>>\n\t\t\t>>\n\t\t\t/RunArray [\n\t\t\t<<\n\t\t\t\t/StyleSheet\n\t\t\t\t<<\n\t\t\t\t\t/StyleSheetData\n\t\t\t\t\t<<\n\t\t\t\t\t\t/Font 0\n\t\t\t\t\t\t/FontSize {font_size:.3}\n\t\t\t\t\t\t/FauxBold {faux_bold}\n\t\t\t\t\t\t/FauxItalic false\n\t\t\t\t\t\t/AutoLeading false\n\t\t\t\t\t\t/Leading {leading:.3}\n\t\t\t\t\t\t/AutoKerning true\n\t\t\t\t\t\t/Kerning 0\n\t\t\t\t\t\t/FillColor\n\t\t\t\t\t\t<<\n\t\t\t\t\t\t\t/Type 1\n\t\t\t\t\t\t\t/Values [ 1.0 {r:.5} {g:.5} {b:.5} ]\n\t\t\t\t\t\t>>\n\t\t\t\t\t>>\n\t\t\t\t>>\n\t\t\t>>\n\t\t\t]\n\t\t\t/RunLengthArray [ {run_len} ]\n\t\t\t/IsJoinable 2\n\t\t>>\n\t\t/GridInfo\n\t\t<<\n\t\t\t/GridIsOn false\n\t\t\t/ShowGrid false\n\t\t\t/GridSize 18.0\n\t\t\t/GridLeading 22.0\n\t\t\t/GridColor << /Type 1 /Values [ 0.0 0.0 0.0 1.0 ] >>\n\t\t\t/GridLeadingFillColor << /Type 1 /Values [ 0.0 0.0 0.0 1.0 ] >>\n\t\t\t/AlignLineHeightToGridFlags false\n\t\t>>\n\t\t/AntiAlias 4\n\t\t/UseFractionalGlyphWidths true\n\t\t/Rendered\n\t\t<<\n\t\t\t/Version 1\n\t\t\t/Shapes\n\t\t\t<<\n\t\t\t\t/WritingDirection 0\n\t\t\t\t/Children [\n\t\t\t\t<<\n\t\t\t\t\t/ShapeType 1\n\t\t\t\t\t/Procession 0\n\t\t\t\t\t/Lines << /WritingDirection 0 /Children [ ] >>\n\t\t\t\t\t/Cookie\n\t\t\t\t\t<<\n\t\t\t\t\t\t/Photoshop\n\t\t\t\t\t\t<<\n\t\t\t\t\t\t\t/ShapeType 1\n\t\t\t\t\t\t\t/BoxBounds [ 0.0 0.0 {width:.1} {height:.1} ]\n\t\t\t\t\t\t\t/Base\n\t\t\t\t\t\t\t<<\n\t\t\t\t\t\t\t\t/ShapeType 1\n\t\t\t\t\t\t\t\t/TransformPoint0 [ 1.0 0.0 ]\n\t\t\t\t\t\t\t\t/TransformPoint1 [ 0.0 1.0 ]\n\t\t\t\t\t\t\t\t/TransformPoint2 [ 0.0 0.0 ]\n\t\t\t\t\t\t\t>>\n\t\t\t\t\t\t>>\n\t\t\t\t\t>>\n\t\t\t\t>>\n\t\t\t\t]\n\t\t\t>>\n\t\t>>\n\t>>\n"
    );
    out.extend_from_slice(mid.as_bytes());

    for dict_name in ["/ResourceDict", "/DocumentResources"] {
        out.extend_from_slice(b"\t");
        out.extend_from_slice(dict_name.as_bytes());
        out.extend_from_slice(
            b"\n\t<<\n\t\t/TheNormalStyleSheet 0\n\t\t/TheNormalParagraphSheet 0\n\t\t/ParagraphSheetSet [\n\t\t<<\n\t\t\t/Name (",
        );
        push_cos_utf16be_string(&mut out, "Normal RGB");
        out.extend_from_slice(
            b")\n\t\t\t/DefaultStyleSheet 0\n\t\t\t/Properties << /Justification 0 /AutoLeading 1.2 /LeadingType 0 >>\n\t\t>>\n\t\t]\n\t\t/StyleSheetSet [\n\t\t<<\n\t\t\t/Name (",
        );
        push_cos_utf16be_string(&mut out, "Normal RGB");
        out.extend_from_slice(
            b")\n\t\t\t/StyleSheetData << /Font 0 /FontSize 12.0 /FillColor << /Type 1 /Values [ 1.0 0.0 0.0 0.0 ] >> /FillFlag true /StrokeFlag false >>\n\t\t>>\n\t\t]\n\t\t/FontSet [\n",
        );
        for (font_name, script, font_type) in [
            ("MicrosoftYaHei", 3_u8, 0_u8),
            ("AdobeHeitiStd-Regular", 3_u8, 2_u8),
            ("Arial", 0_u8, 0_u8),
        ] {
            out.extend_from_slice(b"\t\t<<\n\t\t\t/Name (");
            push_cos_utf16be_string(&mut out, font_name);
            out.extend_from_slice(
                format!(")\n\t\t\t/Script {script}\n\t\t\t/FontType {font_type}\n\t\t\t/Synthetic 0\n\t\t>>\n").as_bytes(),
            );
        }
        out.extend_from_slice(
            b"\t\t]\n\t\t/SuperscriptSize .583\n\t\t/SuperscriptPosition .333\n\t\t/SubscriptSize .583\n\t\t/SubscriptPosition .333\n\t\t/SmallCapSize .7\n\t>>\n",
        );
    }

    out.extend_from_slice(b">>\n");
    out
}

fn push_cos_utf16be_string(dst: &mut Vec<u8>, text: &str) {
    // BOM FE FF + UTF-16BE bytes with PDF/COS literal string escaping for `(`, `)`, `\`
    dst.push(0xFE);
    dst.push(0xFF);
    for unit in text.encode_utf16() {
        for byte in unit.to_be_bytes() {
            if matches!(byte, b'(' | b')' | b'\\') {
                dst.push(b'\\');
            }
            dst.push(byte);
        }
    }
}

fn write_desc_header(dst: &mut Vec<u8>, name: &str, class_id: &str, item_count: u32) {
    write_unicode_string_with_null(dst, name);
    write_desc_key(dst, class_id);
    write_u32(dst, item_count);
}

fn write_desc_key(dst: &mut Vec<u8>, key: &str) {
    let bytes = key.as_bytes();
    if bytes.len() == 4 {
        write_u32(dst, 0);
        dst.extend_from_slice(bytes);
    } else {
        write_u32(dst, bytes.len() as u32);
        dst.extend_from_slice(bytes);
    }
}

fn write_unicode_string_with_null(dst: &mut Vec<u8>, text: &str) {
    let units: Vec<u16> = text.encode_utf16().collect();
    write_u32(dst, (units.len() + 1) as u32);
    for u in units {
        write_u16(dst, u);
    }
    write_u16(dst, 0);
}

fn write_bounds_descriptor(dst: &mut Vec<u8>, class_id: &str, left: f64, top: f64, right: f64, bottom: f64) {
    write_desc_header(dst, "", class_id, 4);
    for (k, v) in [("Left", left), ("Top ", top), ("Rght", right), ("Btom", bottom)] {
        write_desc_key(dst, k);
        dst.extend_from_slice(b"UntF#Pnt");
        write_f64(dst, v);
    }
}

fn encode_rgba_channels_packbits(image: &image::RgbaImage) -> Vec<(i16, Vec<u8>)> {
    let w = image.width() as usize;
    let h = image.height() as usize;
    let raw = image.as_raw();
    let mut row_buf = vec![0_u8; w];
    let mut channels = Vec::with_capacity(4);
    // Standard PSD order: Alpha (-1), R (0), G (1), B (2)
    for &(ch_id, byte_offset) in &[(-1_i16, 3_usize), (0_i16, 0_usize), (1_i16, 1_usize), (2_i16, 2_usize)] {
        let mut row_lengths = Vec::<u16>::with_capacity(h);
        let mut encoded_rows = Vec::<u8>::with_capacity(w * h / 2 + 16);
        for y in 0..h {
            let row_start = y * w * 4;
            for x in 0..w {
                row_buf[x] = raw[row_start + x * 4 + byte_offset];
            }
            let before = encoded_rows.len();
            packbits_encode_row(&row_buf, &mut encoded_rows);
            let rlen = encoded_rows.len() - before;
            row_lengths.push(rlen as u16);
        }
        let mut ch_bytes = Vec::<u8>::with_capacity(2 + h * 2 + encoded_rows.len());
        write_u16(&mut ch_bytes, 1); // Compression = PackBits RLE
        for rlen in row_lengths {
            write_u16(&mut ch_bytes, rlen);
        }
        ch_bytes.extend_from_slice(&encoded_rows);
        channels.push((ch_id, ch_bytes));
    }
    channels
}

fn encode_composite_rgb_packbits(out: &mut Vec<u8>, composite: &image::RgbaImage) {
    let w = composite.width() as usize;
    let h = composite.height() as usize;
    let raw = composite.as_raw();
    let mut row_buf = vec![0_u8; w];
    let mut all_row_lengths = Vec::<u16>::with_capacity(h * 3);
    let mut all_encoded = Vec::<u8>::with_capacity(w * h);

    for byte_offset in [0_usize, 1_usize, 2_usize] {
        for y in 0..h {
            let row_start = y * w * 4;
            for x in 0..w {
                row_buf[x] = raw[row_start + x * 4 + byte_offset];
            }
            let before = all_encoded.len();
            packbits_encode_row(&row_buf, &mut all_encoded);
            all_row_lengths.push((all_encoded.len() - before) as u16);
        }
    }

    write_u16(out, 1); // PackBits RLE
    for rlen in all_row_lengths {
        write_u16(out, rlen);
    }
    out.extend_from_slice(&all_encoded);
}

fn packbits_encode_row(row: &[u8], out: &mut Vec<u8>) {
    let n = row.len();
    let mut i = 0;
    while i < n {
        // Check for a run of >= 3 identical bytes
        let mut run = 1;
        while i + run < n && run < 128 && row[i + run] == row[i] {
            run += 1;
        }
        if run >= 3 {
            out.push((257 - run) as u8); // -(run - 1) as i8
            out.push(row[i]);
            i += run;
            continue;
        }
        // Literal run until next >= 3 repeat or 128 bytes
        let lit_start = i;
        let mut lit_len = 0;
        while i < n && lit_len < 128 {
            let mut next_run = 1;
            while i + next_run < n && next_run < 3 && row[i + next_run] == row[i] {
                next_run += 1;
            }
            if next_run >= 3 && lit_len > 0 {
                break;
            }
            i += 1;
            lit_len += 1;
        }
        out.push((lit_len - 1) as u8);
        out.extend_from_slice(&row[lit_start..lit_start + lit_len]);
    }
}

fn write_u16(dst: &mut Vec<u8>, v: u16) {
    dst.extend_from_slice(&v.to_be_bytes());
}

fn write_i16(dst: &mut Vec<u8>, v: i16) {
    dst.extend_from_slice(&v.to_be_bytes());
}

fn write_u32(dst: &mut Vec<u8>, v: u32) {
    dst.extend_from_slice(&v.to_be_bytes());
}

fn write_i32(dst: &mut Vec<u8>, v: i32) {
    dst.extend_from_slice(&v.to_be_bytes());
}

fn write_f64(dst: &mut Vec<u8>, v: f64) {
    dst.extend_from_slice(&v.to_be_bytes());
}

#[cfg(test)]
mod psd_writer_tests {
    use super::*;

    #[test]
    fn encodes_valid_psd_with_groups_unicode_names_and_tysh_text_layers() {
        let bg = image::RgbaImage::from_pixel(320, 180, image::Rgba([30, 60, 110, 255]));
        let panel = image::RgbaImage::from_pixel(120, 48, image::Rgba([88, 52, 128, 255]));
        let text_preview = image::RgbaImage::from_pixel(80, 22, image::Rgba([255, 250, 240, 220]));

        let nodes = vec![
            PsdNode::Pixel {
                name: "瀑布集市场景".to_string(),
                left: 0,
                top: 0,
                image: bg,
                visible: true,
                opacity: 255,
            },
            PsdNode::Group {
                name: "资料底板".to_string(),
                open: true,
                visible: true,
                children: vec![
                    PsdNode::Pixel {
                        name: "资料底板 · 素材".to_string(),
                        left: 20,
                        top: 12,
                        image: panel,
                        visible: true,
                        opacity: 255,
                    },
                    PsdNode::Text {
                        name: "玩家名称".to_string(),
                        left: 36,
                        top: 22,
                        width: 80,
                        height: 22,
                        spec: PsdTextSpec {
                            text: "星穹旅者".to_string(),
                            font_size_px: 20.0,
                            color_rgb: [255, 250, 245],
                            bold: true,
                            align: PsdTextAlign::Left,
                        },
                        raster_preview: Some(text_preview),
                        visible: true,
                        opacity: 255,
                    },
                ],
            },
        ];

        let bytes = encode_layered_psd(320, 180, &nodes).expect("PSD encoding succeeds");
        assert_eq!(&bytes[0..4], b"8BPS");
        assert_eq!(u16::from_be_bytes([bytes[4], bytes[5]]), 1);
        assert_eq!(u32::from_be_bytes([bytes[14], bytes[15], bytes[16], bytes[17]]), 180);
        assert_eq!(u32::from_be_bytes([bytes[18], bytes[19], bytes[20], bytes[21]]), 320);

        // Verify layer records count = 1 bg + 1 group divider + 1 panel + 1 text + 1 group header = 5
        let mut p = 26usize;
        let cm_len = u32::from_be_bytes(bytes[p..p + 4].try_into().unwrap()) as usize;
        p += 4 + cm_len;
        let ir_len = u32::from_be_bytes(bytes[p..p + 4].try_into().unwrap()) as usize;
        p += 4 + ir_len;
        let lm_len = u32::from_be_bytes(bytes[p..p + 4].try_into().unwrap()) as usize;
        let lm_end = p + 4 + lm_len;
        p += 4;
        let _li_len = u32::from_be_bytes(bytes[p..p + 4].try_into().unwrap()) as usize;
        p += 4;
        let layer_count = i16::from_be_bytes(bytes[p..p + 2].try_into().unwrap());
        assert_eq!(layer_count, 5);
        assert!(lm_end < bytes.len(), "composite image data must follow layer & mask section");

        // Verify Unicode layer name + TySh + lsct + EngineData blocks exist in payload
        assert!(bytes.windows(4).any(|w| w == b"luni"));
        assert!(bytes.windows(4).any(|w| w == b"lsct"));
        assert!(bytes.windows(4).any(|w| w == b"TySh"));
        assert!(bytes.windows(10).any(|w| w == b"EngineData"));
        assert!(bytes.windows(8).any(|w| w == b"warpNone"));
    }
}
