use subrender::{
    blend_overlay_yuv420, frame_timestamp_ms, parse_ass, parse_srt, rgb_to_yuv, Alignment,
    ColorMatrix, Cue, FontRenderer, RenderLimits, RenderedOverlay, SubrenderError, SubtitleBurner,
    SubtitleRecipe, SubtitleStyle, Yuv420PlanesMut, RECIPE_SCHEMA,
};

/// Procedurally constructs a minimal, valid, self-contained TrueType (`.ttf`) font
/// in memory with simple rectangular vector outlines for ASCII printable characters
/// (`0x21..=0x7E`), space (`0x20`), and `.notdef`.
///
/// This allows end-to-end rasterizer and burner tests to run deterministically in any
/// environment (including CI and WASM) without depending on host system fonts.
fn build_minimal_ttf() -> Vec<u8> {
    // Glyph 0 = .notdef, Glyph 1 = ' ' (empty), Glyph 2 = box glyph mapped to 0x21..=0x7E.
    let num_glyphs: u16 = 3;
    let units_per_em: u16 = 1000;

    // Helper for big-endian writes.
    fn push_u16(buf: &mut Vec<u8>, v: u16) {
        buf.extend_from_slice(&v.to_be_bytes());
    }
    fn push_i16(buf: &mut Vec<u8>, v: i16) {
        buf.extend_from_slice(&v.to_be_bytes());
    }
    fn push_u32(buf: &mut Vec<u8>, v: u32) {
        buf.extend_from_slice(&v.to_be_bytes());
    }

    // Simple 1-contour clockwise rectangle glyph: (50, 0) -> (50, 700) -> (550, 700) -> (550, 0).
    let mut rect_glyph = Vec::new();
    push_i16(&mut rect_glyph, 1); // numberOfContours
    push_i16(&mut rect_glyph, 50); // xMin
    push_i16(&mut rect_glyph, 0); // yMin
    push_i16(&mut rect_glyph, 550); // xMax
    push_i16(&mut rect_glyph, 700); // yMax
    push_u16(&mut rect_glyph, 3); // endPtsOfContours[0] = 3 (4 points)
    push_u16(&mut rect_glyph, 0); // instructionLength
                                  // Flags: 4 on-curve points (0x01)
    rect_glyph.extend_from_slice(&[0x01, 0x01, 0x01, 0x01]);
    // xCoordinates (relative i16): 50, 0, +500, 0
    push_i16(&mut rect_glyph, 50);
    push_i16(&mut rect_glyph, 0);
    push_i16(&mut rect_glyph, 500);
    push_i16(&mut rect_glyph, 0);
    // yCoordinates (relative i16): 0, +700, 0, -700
    push_i16(&mut rect_glyph, 0);
    push_i16(&mut rect_glyph, 700);
    push_i16(&mut rect_glyph, 0);
    push_i16(&mut rect_glyph, -700);
    while rect_glyph.len() % 4 != 0 {
        rect_glyph.push(0);
    }

    // glyf table: glyph 0 (rect), glyph 1 (space = empty), glyph 2 (rect).
    let mut glyf = Vec::new();
    let off0 = glyf.len() as u32;
    glyf.extend_from_slice(&rect_glyph);
    let off1 = glyf.len() as u32; // glyph 1 is empty -> off1 == off2
    let off2 = glyf.len() as u32;
    glyf.extend_from_slice(&rect_glyph);
    let off3 = glyf.len() as u32;

    // loca table (long format, indexToLocFormat = 1)
    let mut loca = Vec::new();
    push_u32(&mut loca, off0);
    push_u32(&mut loca, off1);
    push_u32(&mut loca, off2);
    push_u32(&mut loca, off3);

    // head table (54 bytes)
    let mut head = Vec::new();
    push_u32(&mut head, 0x0001_0000); // version 1.0
    push_u32(&mut head, 0x0001_0000); // fontRevision
    push_u32(&mut head, 0); // checkSumAdjustment
    push_u32(&mut head, 0x5F0F_3CF5); // magicNumber
    push_u16(&mut head, 0x000B); // flags
    push_u16(&mut head, units_per_em);
    head.extend_from_slice(&[0u8; 16]); // created + modified
    push_i16(&mut head, 0); // xMin
    push_i16(&mut head, -200); // yMin
    push_i16(&mut head, 600); // xMax
    push_i16(&mut head, 800); // yMax
    push_u16(&mut head, 0); // macStyle
    push_u16(&mut head, 8); // lowestRecPPEM
    push_i16(&mut head, 2); // fontDirectionHint
    push_i16(&mut head, 1); // indexToLocFormat = 1 (32-bit offsets)
    push_i16(&mut head, 0); // glyphDataFormat

    // hhea table (36 bytes)
    let mut hhea = Vec::new();
    push_u32(&mut hhea, 0x0001_0000); // version
    push_i16(&mut hhea, 800); // ascent
    push_i16(&mut hhea, -200); // descent
    push_i16(&mut hhea, 0); // lineGap
    push_u16(&mut hhea, 600); // advanceWidthMax
    push_i16(&mut hhea, 0); // minLeftSideBearing
    push_i16(&mut hhea, 0); // minRightSideBearing
    push_i16(&mut hhea, 550); // xMaxExtent
    push_i16(&mut hhea, 1); // caretSlopeRise
    push_i16(&mut hhea, 0); // caretSlopeRun
    push_i16(&mut hhea, 0); // caretOffset
    hhea.extend_from_slice(&[0u8; 8]); // reserved
    push_i16(&mut hhea, 0); // metricDataFormat
    push_u16(&mut hhea, num_glyphs); // numberOfHMetrics

    // hmtx table: (advanceWidth, lsb) for each glyph
    let mut hmtx = Vec::new();
    push_u16(&mut hmtx, 600);
    push_i16(&mut hmtx, 50);
    push_u16(&mut hmtx, 400); // space
    push_i16(&mut hmtx, 0);
    push_u16(&mut hmtx, 600);
    push_i16(&mut hmtx, 50);

    // maxp table (version 1.0, 32 bytes)
    let mut maxp = Vec::new();
    push_u32(&mut maxp, 0x0001_0000);
    push_u16(&mut maxp, num_glyphs);
    push_u16(&mut maxp, 4); // maxPoints
    push_u16(&mut maxp, 1); // maxContours
    push_u16(&mut maxp, 0); // maxCompositePoints
    push_u16(&mut maxp, 0); // maxCompositeContours
    push_u16(&mut maxp, 2); // maxZones
    push_u16(&mut maxp, 0); // maxTwilightPoints
    push_u16(&mut maxp, 0); // maxStorage
    push_u16(&mut maxp, 0); // maxFunctionDefs
    push_u16(&mut maxp, 0); // maxInstructionDefs
    push_u16(&mut maxp, 0); // maxStackElements
    push_u16(&mut maxp, 0); // maxSizeOfInstructions
    push_u16(&mut maxp, 0); // maxComponentElements
    push_u16(&mut maxp, 0); // maxComponentDepth

    // cmap table: format 4 mapping:
    //   segment 0: 0x0020..=0x0020 -> glyph 1 (space), idDelta = 1 - 0x20 = -31
    //   segment 1: 0x0021..=0x007E -> glyph 2 via glyphIdArray? Even simpler:
    //              use idRangeOffset pointing to a glyphIdArray filled with glyph 2.
    //   segment 2: 0xFFFF..=0xFFFF -> glyph 0
    let printable_count = (0x007Eu16 - 0x0021u16 + 1) as usize;
    let seg_count: u16 = 3;
    let seg_count_x2 = seg_count * 2;
    let mut subtable = Vec::new();
    push_u16(&mut subtable, 4); // format
    let subtable_len_pos = subtable.len();
    push_u16(&mut subtable, 0); // length placeholder
    push_u16(&mut subtable, 0); // language
    push_u16(&mut subtable, seg_count_x2);
    push_u16(&mut subtable, 4); // searchRange
    push_u16(&mut subtable, 1); // entrySelector
    push_u16(&mut subtable, 2); // rangeShift
                                // endCode
    push_u16(&mut subtable, 0x0020);
    push_u16(&mut subtable, 0x007E);
    push_u16(&mut subtable, 0xFFFF);
    push_u16(&mut subtable, 0); // reservedPad
                                // startCode
    push_u16(&mut subtable, 0x0020);
    push_u16(&mut subtable, 0x0021);
    push_u16(&mut subtable, 0xFFFF);
    // idDelta
    push_i16(&mut subtable, 1 - 0x0020);
    push_i16(&mut subtable, 0);
    push_i16(&mut subtable, 1);
    // idRangeOffset (in bytes from this entry's position):
    // seg 0: 0 (use idDelta)
    // seg 1: 4 bytes ahead (skip seg1 entry itself [2] + seg2 entry [2]) -> glyphIdArray[0]
    // seg 2: 0
    push_u16(&mut subtable, 0);
    push_u16(&mut subtable, 4);
    push_u16(&mut subtable, 0);
    // glyphIdArray: every printable ASCII char maps to glyph 2
    for _ in 0..printable_count {
        push_u16(&mut subtable, 2);
    }
    let subtable_len = subtable.len() as u16;
    subtable[subtable_len_pos..subtable_len_pos + 2].copy_from_slice(&subtable_len.to_be_bytes());

    let mut cmap = Vec::new();
    push_u16(&mut cmap, 0); // version
    push_u16(&mut cmap, 1); // numTables
    push_u16(&mut cmap, 3); // platformID (Windows)
    push_u16(&mut cmap, 1); // encodingID (Unicode BMP)
    push_u32(&mut cmap, 12); // offset to subtable
    cmap.extend_from_slice(&subtable);

    // post table (version 3.0, 32 bytes)
    let mut post = Vec::new();
    push_u32(&mut post, 0x0003_0000);
    post.extend_from_slice(&[0u8; 28]);

    // Assemble SFNT tables sorted by tag.
    let tables: [(&[u8; 4], Vec<u8>); 7] = [
        (b"cmap", cmap),
        (b"glyf", glyf),
        (b"head", head),
        (b"hhea", hhea),
        (b"hmtx", hmtx),
        (b"loca", loca),
        (b"maxp", maxp),
    ];
    let mut all_tables: Vec<(&[u8; 4], Vec<u8>)> = tables.into_iter().collect();
    all_tables.push((b"post", post));
    all_tables.sort_by_key(|(tag, _)| *tag);

    let num_tables = all_tables.len() as u16;
    let mut sfnt = Vec::new();
    push_u32(&mut sfnt, 0x0001_0000); // sfntVersion (TrueType)
    push_u16(&mut sfnt, num_tables);
    push_u16(&mut sfnt, 128); // searchRange
    push_u16(&mut sfnt, 3); // entrySelector
    push_u16(&mut sfnt, 0); // rangeShift

    let header_size = 12 + (num_tables as usize) * 16;
    let mut offset = header_size;
    let mut table_records = Vec::new();
    for (tag, data) in &all_tables {
        let len = data.len() as u32;
        let checksum = sfnt_checksum(data);
        table_records.push((*tag, checksum, offset as u32, len));
        offset += (data.len() + 3) & !3;
    }

    for (tag, checksum, off, len) in table_records {
        sfnt.extend_from_slice(tag);
        push_u32(&mut sfnt, checksum);
        push_u32(&mut sfnt, off);
        push_u32(&mut sfnt, len);
    }

    for (_, data) in all_tables {
        sfnt.extend_from_slice(&data);
        while sfnt.len() % 4 != 0 {
            sfnt.push(0);
        }
    }

    sfnt
}

fn sfnt_checksum(data: &[u8]) -> u32 {
    let mut sum = 0u32;
    let mut i = 0;
    while i < data.len() {
        let mut word = [0u8; 4];
        let end = (i + 4).min(data.len());
        word[..end - i].copy_from_slice(&data[i..end]);
        sum = sum.wrapping_add(u32::from_be_bytes(word));
        i += 4;
    }
    sum
}

#[test]
fn cue_timing_exact_integer_math() {
    let cue = Cue::new(1000, 2000, "hello").unwrap();
    assert!(!cue.active_at_ms(999));
    assert!(cue.active_at_ms(1000));
    assert!(cue.active_at_ms(1999));
    assert!(!cue.active_at_ms(2000));

    // Exact 30 fps: frame 30 = 1000ms, frame 60 = 2000ms
    assert!(!cue.active_at_frame(29, 30, 1).unwrap());
    assert!(cue.active_at_frame(30, 30, 1).unwrap());
    assert!(cue.active_at_frame(59, 30, 1).unwrap());
    assert!(!cue.active_at_frame(60, 30, 1).unwrap());

    // Exact 29.97 fps (30000/1001): frame 30 is at 1001ms (active), frame 29 is at 967.63ms (inactive)
    assert!(!cue.active_at_frame(29, 30000, 1001).unwrap());
    assert!(cue.active_at_frame(30, 30000, 1001).unwrap());
    assert_eq!(frame_timestamp_ms(30, 30000, 1001).unwrap(), 1001);

    // Invalid cue range and invalid fps
    assert!(matches!(
        Cue::new(2000, 1000, "bad"),
        Err(SubrenderError::InvalidCueRange {
            start_ms: 2000,
            end_ms: 1000
        })
    ));
    assert!(matches!(
        cue.active_at_frame(0, 0, 1),
        Err(SubrenderError::InvalidFrameRate {
            fps_num: 0,
            fps_den: 1
        })
    ));
}

#[test]
fn srt_parser_handles_bom_crlf_tags_and_alignment() {
    let srt = "\u{FEFF}1\r\n00:00:01,250 --> 00:00:03.500 X1:10 X2:200\r\n{\\an8}<i>First line</i>\r\n<b>Second line</b>\r\n\r\n2\n00:01:02,005 --> 00:01:05,000\n{\\an1}<font color=\"#fff\">Plain & <3</font>\n";
    let cues = parse_srt(srt).unwrap();
    assert_eq!(cues.len(), 2);

    assert_eq!(cues[0].start_ms, 1_250);
    assert_eq!(cues[0].end_ms, 3_500);
    assert_eq!(cues[0].align, Some(Alignment::TopCenter));
    assert_eq!(cues[0].text, "First line\nSecond line");

    assert_eq!(cues[1].start_ms, 62_005);
    assert_eq!(cues[1].end_ms, 65_000);
    assert_eq!(cues[1].align, Some(Alignment::BottomLeft));
    assert_eq!(cues[1].text, "Plain & <3");
}

#[test]
fn ass_parser_handles_events_escapes_commas_and_overrides() {
    let ass = "\u{FEFF}[Script Info]\r\nTitle: Sample\r\n\r\n[Events]\r\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\r\n; comment line\r\nDialogue: 0,0:00:01.50,0:00:04.00,Default,,0,0,0,,{\\an5\\fad(100,100)}Hello, world!\\NLine\\htwo\r\nDialogue: 0,0:00:05.00,0:00:06.25,TopNote,,0,0,0,,{\\an8}Top\\nLine\r\n";
    let cues = parse_ass(ass).unwrap();
    assert_eq!(cues.len(), 2);

    assert_eq!(cues[0].start_ms, 1_500);
    assert_eq!(cues[0].end_ms, 4_000);
    assert_eq!(cues[0].style.as_deref(), Some("Default"));
    assert_eq!(cues[0].align, Some(Alignment::Center));
    assert_eq!(cues[0].text, "Hello, world!\nLine two");

    assert_eq!(cues[1].start_ms, 5_000);
    assert_eq!(cues[1].end_ms, 6_250);
    assert_eq!(cues[1].style.as_deref(), Some("TopNote"));
    assert_eq!(cues[1].align, Some(Alignment::TopCenter));
    assert_eq!(cues[1].text, "Top\nLine");
}

#[test]
fn recipe_json_roundtrip_and_strict_validation() {
    let mut recipe = SubtitleRecipe::new(
        640,
        480,
        30000,
        1001,
        ColorMatrix::Bt601Limited,
        SubtitleStyle::default(),
        vec![Cue::new(1000, 3000, "Test cue").unwrap()],
    );
    recipe.source_sha256 = Some("a".repeat(64));
    assert_eq!(recipe.schema, RECIPE_SCHEMA);

    let json = recipe.to_json_string_pretty().unwrap();
    let parsed = SubtitleRecipe::from_json_str(&json).unwrap();
    assert_eq!(parsed, recipe);

    // deny_unknown_fields rejects unknown top-level properties.
    let bad_unknown = json.replacen("\"schema\":", "\"unexpected_field\": 123, \"schema\":", 1);
    assert!(matches!(
        SubtitleRecipe::from_json_str(&bad_unknown),
        Err(SubrenderError::JsonError(_))
    ));

    // Wrong schema version is rejected.
    let mut bad_schema = recipe.clone();
    bad_schema.schema = "subrender.recipe/99".to_string();
    assert!(matches!(
        bad_schema.validate(),
        Err(SubrenderError::InvalidRecipe(_))
    ));
}

#[test]
fn rgb_to_yuv_exact_reference_points() {
    // Black, white, neutral gray across all 4 matrices
    assert_eq!(
        rgb_to_yuv(0, 0, 0, ColorMatrix::Bt601Limited),
        (16, 128, 128)
    );
    assert_eq!(
        rgb_to_yuv(255, 255, 255, ColorMatrix::Bt601Limited),
        (235, 128, 128)
    );
    assert_eq!(rgb_to_yuv(128, 128, 128, ColorMatrix::Bt601Limited).1, 128);
    assert_eq!(rgb_to_yuv(128, 128, 128, ColorMatrix::Bt601Limited).2, 128);

    assert_eq!(rgb_to_yuv(0, 0, 0, ColorMatrix::Bt601Full), (0, 128, 128));
    assert_eq!(
        rgb_to_yuv(255, 255, 255, ColorMatrix::Bt601Full),
        (255, 128, 128)
    );

    assert_eq!(
        rgb_to_yuv(0, 0, 0, ColorMatrix::Bt709Limited),
        (16, 128, 128)
    );
    assert_eq!(
        rgb_to_yuv(255, 255, 255, ColorMatrix::Bt709Limited),
        (235, 128, 128)
    );

    assert_eq!(rgb_to_yuv(0, 0, 0, ColorMatrix::Bt709Full), (0, 128, 128));
    assert_eq!(
        rgb_to_yuv(255, 255, 255, ColorMatrix::Bt709Full),
        (255, 128, 128)
    );
}

#[test]
fn blend_overlay_yuv420_exact_alpha_and_dirty_mb_rows() {
    let w = 64usize;
    let h = 48usize;
    let mut y = vec![16u8; w * h];
    let mut cb = vec![128u8; (w / 2) * (h / 2)];
    let mut cr = vec![128u8; (w / 2) * (h / 2)];

    // 4x4 opaque red overlay at (10, 14) -> spans y = 14..=17 -> MB rows 0 and 1!
    let mut rgba = Vec::with_capacity(4 * 4 * 4);
    for _ in 0..16 {
        rgba.extend_from_slice(&[255, 0, 0, 255]);
    }
    let overlay = RenderedOverlay {
        x: 10,
        y: 14,
        width: 4,
        height: 4,
        rgba,
    };

    let mut planes = Yuv420PlanesMut::new(w, h, w, w / 2, &mut y, &mut cb, &mut cr).unwrap();
    let dirty = blend_overlay_yuv420(&mut planes, &overlay, ColorMatrix::Bt601Limited)
        .unwrap()
        .unwrap();

    assert_eq!(dirty.min_x, 10);
    assert_eq!(dirty.min_y, 14);
    assert_eq!(dirty.max_x, 13);
    assert_eq!(dirty.max_y, 17);
    assert_eq!(dirty.min_mb_row, 0);
    assert_eq!(dirty.max_mb_row, 1);
    assert_eq!(dirty.mb_row_range(), 0..=1);

    let (red_y, red_cb, red_cr) = rgb_to_yuv(255, 0, 0, ColorMatrix::Bt601Limited);
    assert_eq!(y[14 * w + 10], red_y);
    assert_eq!(cb[7 * (w / 2) + 5], red_cb);
    assert_eq!(cr[7 * (w / 2) + 5], red_cr);
    // Untouched pixel remains unchanged.
    assert_eq!(y[0], 16);
}

#[test]
fn font_renderer_renders_outlined_shadowed_overlay_and_enforces_limits() {
    let ttf = build_minimal_ttf();
    let renderer = FontRenderer::from_ttf_bytes(&ttf).unwrap();
    let style = SubtitleStyle {
        font_size_px: 20,
        outline_px: 2,
        shadow_offset_px: (2, 2),
        alignment: Alignment::BottomCenter,
        ..SubtitleStyle::default()
    };

    let overlay = renderer
        .render_cue("Hello world from subrender", 320, 240, &style)
        .unwrap();
    assert!(!overlay.is_empty());
    overlay.validate().unwrap();
    assert!(overlay.x + overlay.width <= 320);
    assert!(overlay.y + overlay.height <= 240);
    // Bottom-aligned overlay should sit in the lower half of the 240px frame.
    assert!(overlay.y > 120);

    // Top-aligned overlay should sit in the upper half.
    let top_style = SubtitleStyle {
        alignment: Alignment::TopCenter,
        ..style.clone()
    };
    let top_overlay = renderer
        .render_cue("Top title", 320, 240, &top_style)
        .unwrap();
    assert!(!top_overlay.is_empty());
    assert!(top_overlay.y < 80);

    // Resource limit enforcement.
    let tight = FontRenderer::from_ttf_bytes_with_limits(
        &ttf,
        RenderLimits {
            max_frame_width: 128,
            max_frame_height: 128,
            max_overlay_pixels: 100,
        },
    )
    .unwrap();
    assert!(matches!(
        tight.render_cue("Hello", 320, 128, &style),
        Err(SubrenderError::ResourceLimitExceeded {
            what: "frame_width",
            ..
        })
    ));
    assert!(matches!(
        tight.render_cue("Hello", 128, 128, &style),
        Err(SubrenderError::ResourceLimitExceeded {
            what: "overlay_pixels",
            ..
        })
    ));
}

#[test]
fn subtitle_burner_caches_overlays_across_3000_frames() {
    let ttf = build_minimal_ttf();
    let renderer = FontRenderer::from_ttf_bytes(&ttf).unwrap();

    // 15 distinct cues spanning 100 seconds (3,000 frames at 30 fps).
    let mut cues = Vec::new();
    for i in 0..15u64 {
        let start_ms = i * 6_000 + 500;
        let end_ms = start_ms + 4_000;
        cues.push(Cue::new(start_ms, end_ms, format!("Cue number {}", i + 1)).unwrap());
    }

    let style = SubtitleStyle {
        font_size_px: 16,
        outline_px: 1,
        shadow_offset_px: (1, 1),
        margin_x_px: 16,
        margin_y_px: 16,
        ..SubtitleStyle::default()
    };

    let mut burner = SubtitleBurner::new(renderer, cues, style, ColorMatrix::Bt601Limited).unwrap();

    let w = 160usize;
    let h = 128usize;
    let mut y = vec![16u8; w * h];
    let mut cb = vec![128u8; (w / 2) * (h / 2)];
    let mut cr = vec![128u8; (w / 2) * (h / 2)];

    let mut burned_frames = 0usize;
    for frame_idx in 0..3000usize {
        // Reset only the luma/chroma planes lightly when needed (or reuse directly).
        let mut planes = Yuv420PlanesMut::new(w, h, w, w / 2, &mut y, &mut cb, &mut cr).unwrap();
        if let Some(dirty) = burner
            .burn_frame_yuv420(frame_idx, 30, 1, &mut planes)
            .unwrap()
        {
            burned_frames += 1;
            assert!(dirty.max_mb_row < h / 16);
        }
    }

    // 15 cues * 4s * 30fps = 1,800 active frames, but only 15 rasterizations cached!
    assert_eq!(burned_frames, 1800);
    assert_eq!(burner.cache_len(), 15);
}
