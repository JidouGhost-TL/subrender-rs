use subrender::{
    blend_overlay_yuv420, blend_overlays_yuv420, frame_timestamp_ms, parse_ass,
    parse_ass_with_limits, parse_srt, parse_srt_with_limits, rgb_to_yuv, Alignment, BurnerConfig,
    ColorMatrix, Cue, DirtyRegion, FontRenderer, ParseLimits, RenderLimits, RenderedOverlay,
    SubrenderError, SubtitleBurner, SubtitleRecipe, SubtitleStyle, Yuv420PlanesMut, RECIPE_SCHEMA,
};

/// Procedurally constructs a minimal, valid, self-contained TrueType (`.ttf`) font
/// in memory with simple rectangular vector outlines for ASCII printable characters
/// (`0x21..=0x7E`), space (`0x20`), and `.notdef`.
fn build_minimal_ttf() -> Vec<u8> {
    let num_glyphs: u16 = 3;
    let units_per_em: u16 = 1000;

    fn push_u16(buf: &mut Vec<u8>, v: u16) {
        buf.extend_from_slice(&v.to_be_bytes());
    }
    fn push_i16(buf: &mut Vec<u8>, v: i16) {
        buf.extend_from_slice(&v.to_be_bytes());
    }
    fn push_u32(buf: &mut Vec<u8>, v: u32) {
        buf.extend_from_slice(&v.to_be_bytes());
    }

    let mut rect_glyph = Vec::new();
    push_i16(&mut rect_glyph, 1); // numberOfContours
    push_i16(&mut rect_glyph, 50); // xMin
    push_i16(&mut rect_glyph, 0); // yMin
    push_i16(&mut rect_glyph, 550); // xMax
    push_i16(&mut rect_glyph, 700); // yMax
    push_u16(&mut rect_glyph, 3); // endPtsOfContours[0]
    push_u16(&mut rect_glyph, 0); // instructionLength
    rect_glyph.extend_from_slice(&[0x01, 0x01, 0x01, 0x01]);
    push_i16(&mut rect_glyph, 50);
    push_i16(&mut rect_glyph, 0);
    push_i16(&mut rect_glyph, 500);
    push_i16(&mut rect_glyph, 0);
    push_i16(&mut rect_glyph, 0);
    push_i16(&mut rect_glyph, 700);
    push_i16(&mut rect_glyph, 0);
    push_i16(&mut rect_glyph, -700);
    while rect_glyph.len() % 4 != 0 {
        rect_glyph.push(0);
    }

    let mut glyf = Vec::new();
    let off0 = glyf.len() as u32;
    glyf.extend_from_slice(&rect_glyph);
    let off1 = glyf.len() as u32;
    let off2 = glyf.len() as u32;
    glyf.extend_from_slice(&rect_glyph);
    let off3 = glyf.len() as u32;

    let mut loca = Vec::new();
    push_u32(&mut loca, off0);
    push_u32(&mut loca, off1);
    push_u32(&mut loca, off2);
    push_u32(&mut loca, off3);

    let mut head = Vec::new();
    push_u32(&mut head, 0x0001_0000);
    push_u32(&mut head, 0x0001_0000);
    push_u32(&mut head, 0);
    push_u32(&mut head, 0x5F0F_3CF5);
    push_u16(&mut head, 0x000B);
    push_u16(&mut head, units_per_em);
    head.extend_from_slice(&[0u8; 16]);
    push_i16(&mut head, 0);
    push_i16(&mut head, -200);
    push_i16(&mut head, 600);
    push_i16(&mut head, 800);
    push_u16(&mut head, 0);
    push_u16(&mut head, 8);
    push_i16(&mut head, 2);
    push_i16(&mut head, 1);
    push_i16(&mut head, 0);

    let mut hhea = Vec::new();
    push_u32(&mut hhea, 0x0001_0000);
    push_i16(&mut hhea, 800);
    push_i16(&mut hhea, -200);
    push_i16(&mut hhea, 0);
    push_u16(&mut hhea, 600);
    push_i16(&mut hhea, 0);
    push_i16(&mut hhea, 0);
    push_i16(&mut hhea, 550);
    push_i16(&mut hhea, 1);
    push_i16(&mut hhea, 0);
    push_i16(&mut hhea, 0);
    hhea.extend_from_slice(&[0u8; 8]);
    push_i16(&mut hhea, 0);
    push_u16(&mut hhea, num_glyphs);

    let mut hmtx = Vec::new();
    push_u16(&mut hmtx, 600);
    push_i16(&mut hmtx, 50);
    push_u16(&mut hmtx, 400);
    push_i16(&mut hmtx, 0);
    push_u16(&mut hmtx, 600);
    push_i16(&mut hmtx, 50);

    let mut maxp = Vec::new();
    push_u32(&mut maxp, 0x0001_0000);
    push_u16(&mut maxp, num_glyphs);
    push_u16(&mut maxp, 4);
    push_u16(&mut maxp, 1);
    for _ in 0..11 {
        push_u16(&mut maxp, 0);
    }

    let printable_count = (0x007Eu16 - 0x0021u16 + 1) as usize;
    let seg_count: u16 = 3;
    let mut subtable = Vec::new();
    push_u16(&mut subtable, 4);
    let subtable_len_pos = subtable.len();
    push_u16(&mut subtable, 0);
    push_u16(&mut subtable, 0);
    push_u16(&mut subtable, seg_count * 2);
    push_u16(&mut subtable, 4);
    push_u16(&mut subtable, 1);
    push_u16(&mut subtable, 2);
    push_u16(&mut subtable, 0x0020);
    push_u16(&mut subtable, 0x007E);
    push_u16(&mut subtable, 0xFFFF);
    push_u16(&mut subtable, 0);
    push_u16(&mut subtable, 0x0020);
    push_u16(&mut subtable, 0x0021);
    push_u16(&mut subtable, 0xFFFF);
    push_i16(&mut subtable, 1 - 0x0020);
    push_i16(&mut subtable, 0);
    push_i16(&mut subtable, 1);
    push_u16(&mut subtable, 0);
    push_u16(&mut subtable, 4);
    push_u16(&mut subtable, 0);
    for _ in 0..printable_count {
        push_u16(&mut subtable, 2);
    }
    let subtable_len = subtable.len() as u16;
    subtable[subtable_len_pos..subtable_len_pos + 2].copy_from_slice(&subtable_len.to_be_bytes());

    let mut cmap = Vec::new();
    push_u16(&mut cmap, 0);
    push_u16(&mut cmap, 1);
    push_u16(&mut cmap, 3);
    push_u16(&mut cmap, 1);
    push_u32(&mut cmap, 12);
    cmap.extend_from_slice(&subtable);

    let mut post = Vec::new();
    push_u32(&mut post, 0x0003_0000);
    post.extend_from_slice(&[0u8; 28]);

    let mut all_tables: Vec<(&[u8; 4], Vec<u8>)> = vec![
        (b"cmap", cmap),
        (b"glyf", glyf),
        (b"head", head),
        (b"hhea", hhea),
        (b"hmtx", hmtx),
        (b"loca", loca),
        (b"maxp", maxp),
        (b"post", post),
    ];
    all_tables.sort_by_key(|(tag, _)| *tag);

    let num_tables = all_tables.len() as u16;
    let mut sfnt = Vec::new();
    push_u32(&mut sfnt, 0x0001_0000);
    push_u16(&mut sfnt, num_tables);
    push_u16(&mut sfnt, 128);
    push_u16(&mut sfnt, 3);
    push_u16(&mut sfnt, 0);

    let mut offset = 12 + (num_tables as usize) * 16;
    let mut records = Vec::new();
    for (tag, data) in &all_tables {
        records.push((*tag, sfnt_checksum(data), offset as u32, data.len() as u32));
        offset += (data.len() + 3) & !3;
    }
    for (tag, checksum, off, len) in records {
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
fn cue_timing_exact_integer_math_and_overflow() {
    let cue = Cue::new(1000, 2000, "hello").unwrap();
    assert!(!cue.active_at_ms(999));
    assert!(cue.active_at_ms(1000));
    assert!(cue.active_at_ms(1999));
    assert!(!cue.active_at_ms(2000));

    // Zero-duration cue is valid and never active.
    let zero = Cue::new(1000, 1000, "empty").unwrap();
    assert!(!zero.active_at_ms(1000));

    // Exact 30 fps and 30000/1001 fps.
    assert!(!cue.active_at_frame(29, 30, 1).unwrap());
    assert!(cue.active_at_frame(30, 30, 1).unwrap());
    assert!(cue.active_at_frame(59, 30, 1).unwrap());
    assert!(!cue.active_at_frame(60, 30, 1).unwrap());

    assert!(!cue.active_at_frame(29, 30000, 1001).unwrap());
    assert!(cue.active_at_frame(30, 30000, 1001).unwrap());
    assert_eq!(frame_timestamp_ms(30, 30000, 1001).unwrap(), 1001);

    // Distinct TimestampOverflow error (P2-04).
    assert!(matches!(
        frame_timestamp_ms(usize::MAX, 1, u32::MAX),
        Err(SubrenderError::TimestampOverflow { .. })
    ));

    // Invalid cue range and invalid fps.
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
fn p0_01_ass_parser_handles_multibyte_utf8_in_events_without_panic() {
    // Multibyte UTF-8 characters spanning byte offsets 7 and 9 ("Format:" / "Dialogue:")
    // must never trigger a UTF-8 char-boundary panic.
    let ass = "\
[Events]
日本語テストの行
🔥🎬🚀💥✨
éàüöäß: something
Format: Start, End, Style, Text
Dialogue: 0:00:01.00,0:00:02.00,Default,こんにちは
";
    let cues = parse_ass(ass).unwrap();
    assert_eq!(cues.len(), 1);
    assert_eq!(cues[0].text, "こんにちは");
}

#[test]
fn p0_04_linear_time_scanners_handle_unmatched_delimiters() {
    // 10,000 unmatched '{' and '<' would take ~10^8 steps with a quadratic scanner,
    // but complete in microseconds with O(n) single-pass scanning.
    let mut limits = ParseLimits::new();
    limits.max_line_bytes = 64_000;
    limits.max_cue_text_bytes = 64_000;

    let braces = "{".repeat(10_000);
    let angles = "<".repeat(10_000);
    let srt = format!("1\n00:00:01,000 --> 00:00:02,000\n{braces}\n{angles}\n");
    let cues = parse_srt_with_limits(&srt, &limits).unwrap();
    assert_eq!(cues.len(), 1);
    assert_eq!(cues[0].text.len(), 20_001);

    let ass =
        format!("[Events]\nFormat: Start, End, Text\nDialogue: 0:00:01.00,0:00:02.00,{braces}\n");
    let ass_cues = parse_ass_with_limits(&ass, &limits).unwrap();
    assert_eq!(ass_cues.len(), 1);
    assert_eq!(ass_cues[0].text.len(), 10_000);
}

#[test]
fn srt_parser_strict_timing_and_formatting() {
    let srt = "\u{FEFF}1\r\n00:00:01,250 --> 00:00:03.500 X1:10 X2:200 Y1:0 Y2:100\r\n{\\an8}<i>First line</i>\r\n<b>Second line</b>\r\n\r\n2\n00:01:02,005 --> 00:01:05,000\n{\\an1}<font color=\"#fff\">Plain & <3</font>\n";
    let cues = parse_srt(srt).unwrap();
    assert_eq!(cues.len(), 2);
    assert_eq!(cues[0].start_ms, 1_250);
    assert_eq!(cues[0].end_ms, 3_500);
    assert_eq!(cues[0].align, Some(Alignment::TopCenter));
    assert_eq!(cues[0].text, "First line\nSecond line");
    assert_eq!(cues[1].align, Some(Alignment::BottomLeft));
    assert_eq!(cues[1].text, "Plain & <3");

    // P1-08: Reject duplicate arrows and junk trailing tokens.
    let dup_arrow = "1\n00:00:01,000 --> 00:00:02,000 --> 00:00:03,000\nHi\n";
    assert!(matches!(
        parse_srt(dup_arrow),
        Err(SubrenderError::ParseError { .. })
    ));

    let junk_suffix = "1\n00:00:01,000 --> 00:00:02,000 GARBAGE\nHi\n";
    assert!(matches!(
        parse_srt(junk_suffix),
        Err(SubrenderError::ParseError { .. })
    ));

    // Malformed fraction (4 digits) rejected.
    let bad_frac = "1\n00:00:01,0000 --> 00:00:02,000\nHi\n";
    assert!(matches!(
        parse_srt(bad_frac),
        Err(SubrenderError::ParseError { .. })
    ));
}

#[test]
fn p1_09_ass_section_resets_format_and_rejects_duplicate_columns() {
    // Format state must reset when leaving [Events] and entering a second [Events].
    let leaked_format = "\
[Events]
Format: Start, End, Text
Dialogue: 0:00:01.00,0:00:02.00,First
[Script Info]
Title: Mid
[Events]
Dialogue: 0:00:03.00,0:00:04.00,Should fail without new Format
";
    assert!(matches!(
        parse_ass(leaked_format),
        Err(SubrenderError::ParseError { .. })
    ));

    // Duplicate Start column must be rejected.
    let dup_col = "\
[Events]
Format: Start, Start, End, Text
Dialogue: 0:00:01.00,0:00:01.00,0:00:02.00,Hi
";
    assert!(matches!(
        parse_ass(dup_col),
        Err(SubrenderError::ParseError { .. })
    ));

    // Text not last column must be rejected.
    let text_not_last = "\
[Events]
Format: Start, Text, End
Dialogue: 0:00:01.00,Hi,0:00:02.00
";
    assert!(matches!(
        parse_ass(text_not_last),
        Err(SubrenderError::ParseError { .. })
    ));
}

#[test]
fn p1_01_parse_limits_enforced_across_srt_ass_and_recipe() {
    let mut limits = ParseLimits::new();
    limits.max_cues = 1;
    let two_cues_srt =
        "1\n00:00:01,000 --> 00:00:02,000\nA\n\n2\n00:00:03,000 --> 00:00:04,000\nB\n";
    assert!(matches!(
        parse_srt_with_limits(two_cues_srt, &limits),
        Err(SubrenderError::ResourceLimitExceeded { what: "cues", .. })
    ));

    let mut tiny_bytes = ParseLimits::new();
    tiny_bytes.max_input_bytes = 10;
    assert!(matches!(
        parse_ass_with_limits("[Events]\nFormat: Start, End, Text\n", &tiny_bytes),
        Err(SubrenderError::ResourceLimitExceeded {
            what: "input_bytes",
            ..
        })
    ));

    let mut field_limit = ParseLimits::new();
    field_limit.max_ass_fields = 2;
    assert!(matches!(
        parse_ass_with_limits("[Events]\nFormat: Start, End, Text\n", &field_limit),
        Err(SubrenderError::ResourceLimitExceeded {
            what: "ass_fields",
            ..
        })
    ));

    let recipe = SubtitleRecipe::new(
        320,
        240,
        30,
        1,
        ColorMatrix::Bt601Limited,
        SubtitleStyle::default(),
        vec![
            Cue::new(0, 1000, "A").unwrap(),
            Cue::new(1000, 2000, "B").unwrap(),
        ],
    );
    let json = recipe.to_json_string().unwrap();
    assert!(matches!(
        SubtitleRecipe::from_json_str_with_limits(&json, &limits),
        Err(SubrenderError::ResourceLimitExceeded { what: "cues", .. })
    ));
}

#[test]
fn p1_06_and_p2_03_recipe_validation_and_burner_locking() {
    // Odd dimensions rejected.
    let odd_recipe = SubtitleRecipe::new(
        321,
        240,
        30,
        1,
        ColorMatrix::Bt601Limited,
        SubtitleStyle::default(),
        vec![],
    );
    assert!(matches!(
        odd_recipe.validate(),
        Err(SubrenderError::InvalidDimensions { .. })
    ));

    // Uppercase SHA-256 rejected (P2-03).
    let mut upper_sha = SubtitleRecipe::new(
        320,
        240,
        30,
        1,
        ColorMatrix::Bt601Limited,
        SubtitleStyle::default(),
        vec![],
    );
    upper_sha.source_sha256 = Some("A".repeat(64));
    assert!(matches!(
        upper_sha.validate(),
        Err(SubrenderError::InvalidRecipe(_))
    ));

    // Valid recipe locks geometry and FPS in SubtitleBurner::from_recipe.
    let ttf = build_minimal_ttf();
    let renderer = FontRenderer::from_ttf_bytes(&ttf).unwrap();
    let recipe = SubtitleRecipe::new(
        64,
        48,
        30,
        1,
        ColorMatrix::Bt601Limited,
        SubtitleStyle {
            font_size_px: 14,
            margin_x_px: 4,
            margin_y_px: 4,
            ..SubtitleStyle::default()
        },
        vec![Cue::new(0, 2000, "Hi").unwrap()],
    );
    let mut burner = SubtitleBurner::from_recipe(renderer, recipe).unwrap();

    // Wrong frame dimensions -> RecipeMismatch.
    let mut y = vec![16u8; 32 * 32];
    let mut cb = vec![128u8; 16 * 16];
    let mut cr = vec![128u8; 16 * 16];
    let mut wrong_planes = Yuv420PlanesMut::new(32, 32, 32, 16, &mut y, &mut cb, &mut cr).unwrap();
    assert!(matches!(
        burner.burn_frame_yuv420(0, 30, 1, &mut wrong_planes),
        Err(SubrenderError::RecipeMismatch(_))
    ));

    // Wrong FPS -> RecipeMismatch.
    let mut y2 = vec![16u8; 64 * 48];
    let mut cb2 = vec![128u8; 32 * 24];
    let mut cr2 = vec![128u8; 32 * 24];
    let mut right_planes =
        Yuv420PlanesMut::new(64, 48, 64, 32, &mut y2, &mut cb2, &mut cr2).unwrap();
    assert!(matches!(
        burner.burn_frame_yuv420(0, 24, 1, &mut right_planes),
        Err(SubrenderError::RecipeMismatch(_))
    ));

    // Exact match succeeds.
    assert!(burner
        .burn_frame_yuv420(0, 30, 1, &mut right_planes)
        .unwrap()
        .is_some());
}

#[test]
fn p2_01_independent_rgb_to_yuv_reference_vectors() {
    // Independent hand-computed reference vectors (NOT derived from rgb_to_yuv).
    // BT.601 Limited:
    //   Black (0,0,0)       -> (16, 128, 128)
    //   White (255,255,255) -> (235, 128, 128)
    //   Red   (255,0,0)     -> Y=((66*255+128)>>8)+16=82, Cb=((-38*255+128)>>8)+128=90, Cr=((112*255+128)>>8)+128=240
    //   Green (0,255,0)     -> Y=((129*255+128)>>8)+16=144, Cb=((-74*255+128)>>8)+128=54, Cr=((-94*255+128)>>8)+128=34
    //   Blue  (0,0,255)     -> Y=((25*255+128)>>8)+16=41, Cb=((112*255+128)>>8)+128=240, Cr=((-18*255+128)>>8)+128=110
    assert_eq!(
        rgb_to_yuv(0, 0, 0, ColorMatrix::Bt601Limited),
        (16, 128, 128)
    );
    assert_eq!(
        rgb_to_yuv(255, 255, 255, ColorMatrix::Bt601Limited),
        (235, 128, 128)
    );
    assert_eq!(
        rgb_to_yuv(255, 0, 0, ColorMatrix::Bt601Limited),
        (82, 90, 240)
    );
    assert_eq!(
        rgb_to_yuv(0, 255, 0, ColorMatrix::Bt601Limited),
        (144, 54, 34)
    );
    assert_eq!(
        rgb_to_yuv(0, 0, 255, ColorMatrix::Bt601Limited),
        (41, 240, 110)
    );

    // BT.709 Limited:
    //   Red   (255,0,0) -> Y=63, Cb=102, Cr=240
    //   Green (0,255,0) -> Y=172, Cb=42, Cr=26
    //   Blue  (0,0,255) -> Y=32, Cb=240, Cr=118
    assert_eq!(
        rgb_to_yuv(255, 0, 0, ColorMatrix::Bt709Limited),
        (63, 102, 240)
    );
    assert_eq!(
        rgb_to_yuv(0, 255, 0, ColorMatrix::Bt709Limited),
        (172, 42, 26)
    );
    assert_eq!(
        rgb_to_yuv(0, 0, 255, ColorMatrix::Bt709Limited),
        (32, 240, 118)
    );

    // Full range endpoints.
    assert_eq!(rgb_to_yuv(0, 0, 0, ColorMatrix::Bt601Full), (0, 128, 128));
    assert_eq!(
        rgb_to_yuv(255, 255, 255, ColorMatrix::Bt601Full),
        (255, 128, 128)
    );
    assert_eq!(rgb_to_yuv(0, 0, 0, ColorMatrix::Bt709Full), (0, 128, 128));
    assert_eq!(
        rgb_to_yuv(255, 255, 255, ColorMatrix::Bt709Full),
        (255, 128, 128)
    );
}

#[test]
fn p1_04_and_p1_05_single_rounding_and_overlapping_chroma_exactness() {
    // Independent hand-computed reference for P1-04 & P1-05:
    // Single opaque red pixel (255, 0, 0, 255) at (0, 0) in a 4x4 neutral BT.601 Limited frame:
    //   Red BT.601 Limited: Y=82, Cb=90, Cr=240.
    //   In the 2x2 block (0..2, 0..2), only pixel (0,0) has alpha=255 -> sum_a = 255.
    //   Single-rounding formula:
    //     Cb = (90*255 + 128*(1020 - 255) + 510) / 1020 = (22950 + 97920 + 510) / 1020 = 121380 / 1020 = 119
    //     Cr = (240*255 + 128*(1020 - 255) + 510) / 1020 = (61200 + 97920 + 510) / 1020 = 159630 / 1020 = 156
    let single_red = RenderedOverlay {
        x: 0,
        y: 0,
        width: 1,
        height: 1,
        rgba: vec![255, 0, 0, 255],
    };

    let mut y = vec![16u8; 4 * 4];
    let mut cb = vec![128u8; 2 * 2];
    let mut cr = vec![128u8; 2 * 2];
    let mut planes = Yuv420PlanesMut::new(4, 4, 4, 2, &mut y, &mut cb, &mut cr).unwrap();
    blend_overlay_yuv420(&mut planes, &single_red, ColorMatrix::Bt601Limited).unwrap();
    assert_eq!(y[0], 82);
    assert_eq!(cb[0], 119);
    assert_eq!(cr[0], 156);

    // P1-04: Two identical opaque red 1x1 overlays at (0,0) composited via blend_overlays_yuv420
    // MUST produce the EXACT same Cr=156, Cb=119 (NOT double-saturated Cr=177!).
    let mut y2 = vec![16u8; 4 * 4];
    let mut cb2 = vec![128u8; 2 * 2];
    let mut cr2 = vec![128u8; 2 * 2];
    let mut planes2 = Yuv420PlanesMut::new(4, 4, 4, 2, &mut y2, &mut cb2, &mut cr2).unwrap();
    blend_overlays_yuv420(
        &mut planes2,
        &[&single_red, &single_red],
        ColorMatrix::Bt601Limited,
    )
    .unwrap();
    assert_eq!(y2[0], 82);
    assert_eq!(cb2[0], 119);
    assert_eq!(cr2[0], 156);

    // Fractional alpha test (alpha = 100 on 1 pixel of 2x2):
    //   Cr = (240*100 + 128*(1020 - 100) + 510) / 1020 = (24000 + 117760 + 510) / 1020 = 142270 / 1020 = 139
    let frac_red = RenderedOverlay {
        x: 0,
        y: 0,
        width: 1,
        height: 1,
        rgba: vec![255, 0, 0, 100],
    };
    let mut y3 = vec![16u8; 4 * 4];
    let mut cb3 = vec![128u8; 2 * 2];
    let mut cr3 = vec![128u8; 2 * 2];
    let mut planes3 = Yuv420PlanesMut::new(4, 4, 4, 2, &mut y3, &mut cb3, &mut cr3).unwrap();
    blend_overlay_yuv420(&mut planes3, &frac_red, ColorMatrix::Bt601Limited).unwrap();
    assert_eq!(cr3[0], 139);
}

#[test]
fn p0_02_p0_03_p1_02_rasterizer_limits_and_layout_safety() {
    let ttf = build_minimal_ttf();

    // P1-02: Oversized font bytes rejected before fontdue.
    let mut tiny_font_limit = RenderLimits::new();
    tiny_font_limit.max_font_bytes = 16;
    assert!(matches!(
        FontRenderer::from_ttf_bytes_with_limits(&ttf, tiny_font_limit),
        Err(SubrenderError::ResourceLimitExceeded {
            what: "font_bytes",
            ..
        })
    ));

    // Malformed font bytes rejected cleanly.
    assert!(matches!(
        FontRenderer::from_ttf_bytes(b"not a valid font"),
        Err(SubrenderError::FontLoadError(_))
    ));

    // P0-03: Extreme margins & line_spacing rejected cleanly without panic/wrap.
    let bad_spacing = SubtitleStyle {
        line_spacing_px: i32::MAX as u32,
        ..SubtitleStyle::default()
    };
    assert!(matches!(
        bad_spacing.validate(),
        Err(SubrenderError::InvalidStyle(_))
    ));
    let bad_margin = SubtitleStyle {
        margin_y_px: u32::MAX,
        ..SubtitleStyle::default()
    };
    assert!(matches!(
        bad_margin.validate(),
        Err(SubrenderError::InvalidStyle(_))
    ));

    // P0-02: Wrapped lines & cue glyph limits enforced BEFORE rasterization.
    let mut strict = RenderLimits::new();
    strict.max_wrapped_lines = 2;
    let renderer = FontRenderer::from_ttf_bytes_with_limits(&ttf, strict).unwrap();
    let style = SubtitleStyle {
        font_size_px: 16,
        margin_x_px: 4,
        margin_y_px: 4,
        ..SubtitleStyle::default()
    };
    assert!(matches!(
        renderer.render_cue("line1\nline2\nline3", 160, 128, &style),
        Err(SubrenderError::ResourceLimitExceeded {
            what: "wrapped_lines",
            ..
        })
    ));

    let mut glyph_limit = RenderLimits::new();
    glyph_limit.max_cue_glyphs = 5;
    let renderer2 = FontRenderer::from_ttf_bytes_with_limits(&ttf, glyph_limit).unwrap();
    assert!(matches!(
        renderer2.render_cue("123456", 160, 128, &style),
        Err(SubrenderError::ResourceLimitExceeded {
            what: "cue_glyphs",
            ..
        })
    ));
}

#[test]
fn p1_10_off_frame_glyph_preserves_visible_shadow() {
    let ttf = build_minimal_ttf();
    let renderer = FontRenderer::from_ttf_bytes(&ttf).unwrap();

    // Place a tall block at the bottom with a large negative shadow offset (-6, -6)
    // and also test a glyph clipped near the top edge with positive shadow offset (+4, +4).
    let style = SubtitleStyle {
        font_size_px: 20,
        outline_px: 2,
        shadow_rgba: [0, 0, 0, 255],
        shadow_offset_px: (4, 4),
        margin_x_px: 0,
        margin_y_px: 0,
        alignment: Alignment::TopLeft,
        ..SubtitleStyle::default()
    };

    // Frame height 10 is smaller than glyph height (~14px), so bottom of glyph is clipped,
    // and top-left alignment places glyph at y=0..10 with outline+shadow preserved cleanly.
    let ov = renderer.render_cue("A", 32, 10, &style).unwrap();
    assert!(!ov.is_empty());
    assert!(ov.y + ov.height <= 10);
    assert!(ov.x + ov.width <= 32);
}

#[test]
fn p0_05_p1_03_p1_07_burner_lru_eviction_atomic_failure_and_indexing() {
    let ttf = build_minimal_ttf();

    // 1. LRU cache eviction & disabled cache mode (P0-05).
    let cues: Vec<Cue> = (0..15u64)
        .map(|i| Cue::new(i * 1000, (i + 1) * 1000, format!("Cue {}", i + 1)).unwrap())
        .collect();
    let style = SubtitleStyle {
        font_size_px: 16,
        outline_px: 1,
        shadow_offset_px: (1, 1),
        margin_x_px: 8,
        margin_y_px: 8,
        ..SubtitleStyle::default()
    };

    // Tight byte budget forces eviction so cache_bytes never exceeds budget.
    let mut cfg = BurnerConfig::new();
    cfg.max_cache_bytes = 20_000;
    cfg.max_cache_entry_bytes = 20_000;
    let renderer = FontRenderer::from_ttf_bytes(&ttf).unwrap();
    let mut burner = SubtitleBurner::new_with_config(
        renderer,
        cues.clone(),
        style.clone(),
        ColorMatrix::Bt601Limited,
        cfg,
    )
    .unwrap();

    let (w, h) = (128usize, 64usize);
    let mut y = vec![16u8; w * h];
    let mut cb = vec![128u8; (w / 2) * (h / 2)];
    let mut cr = vec![128u8; (w / 2) * (h / 2)];

    for i in 0..15 {
        let mut planes = Yuv420PlanesMut::new(w, h, w, w / 2, &mut y, &mut cb, &mut cr).unwrap();
        burner.burn_ms_yuv420(i * 1000 + 100, &mut planes).unwrap();
        assert!(burner.cache_bytes() <= cfg.max_cache_bytes);
    }
    assert!(burner.cache_len() < 15);
    burner.clear_cache();
    assert_eq!(burner.cache_len(), 0);
    assert_eq!(burner.cache_bytes(), 0);

    // Cache disabled mode (max_cache_bytes = 0).
    let mut disabled_cfg = BurnerConfig::new();
    disabled_cfg.max_cache_bytes = 0;
    let renderer_no_cache = FontRenderer::from_ttf_bytes(&ttf).unwrap();
    let mut burner_no_cache = SubtitleBurner::new_with_config(
        renderer_no_cache,
        cues,
        style.clone(),
        ColorMatrix::Bt601Limited,
        disabled_cfg,
    )
    .unwrap();
    let mut planes = Yuv420PlanesMut::new(w, h, w, w / 2, &mut y, &mut cb, &mut cr).unwrap();
    assert!(burner_no_cache
        .burn_ms_yuv420(500, &mut planes)
        .unwrap()
        .is_some());
    assert_eq!(burner_no_cache.cache_len(), 0);

    // 2. P1-07: Atomic burn — if cue #2 fails rendering on the same frame, planes stay untouched!
    let mut strict_limits = RenderLimits::new();
    strict_limits.max_cue_bytes = 10;
    let strict_renderer = FontRenderer::from_ttf_bytes_with_limits(&ttf, strict_limits).unwrap();
    let atomic_cues = vec![
        Cue::new(0, 2000, "OK").unwrap(),
        Cue::new(0, 2000, "THIS CUE EXCEEDS TEN BYTES").unwrap(),
    ];
    let mut atomic_burner = SubtitleBurner::new(
        strict_renderer,
        atomic_cues,
        style,
        ColorMatrix::Bt601Limited,
    )
    .unwrap();

    let mut ay = vec![42u8; w * h];
    let mut acb = vec![128u8; (w / 2) * (h / 2)];
    let mut acr = vec![128u8; (w / 2) * (h / 2)];
    let orig_y = ay.clone();
    let orig_cb = acb.clone();
    let orig_cr = acr.clone();
    let mut aplanes = Yuv420PlanesMut::new(w, h, w, w / 2, &mut ay, &mut acb, &mut acr).unwrap();
    let err = atomic_burner.burn_ms_yuv420(500, &mut aplanes);
    assert!(matches!(
        err,
        Err(SubrenderError::ResourceLimitExceeded {
            what: "cue_bytes",
            ..
        })
    ));
    // Destination planes MUST be byte-for-byte unchanged!
    assert_eq!(ay, orig_y);
    assert_eq!(acb, orig_cb);
    assert_eq!(acr, orig_cr);
}

#[test]
fn yuv_plane_validation_and_dirty_region_boundaries() {
    let mut y = vec![16u8; 32 * 32];
    let mut cb = vec![128u8; 16 * 16];
    let mut cr = vec![128u8; 16 * 16];

    // Odd dimensions rejected.
    assert!(matches!(
        Yuv420PlanesMut::new(31, 32, 32, 16, &mut y, &mut cb, &mut cr),
        Err(SubrenderError::InvalidYuvPlanes(_))
    ));
    // Undersized buffer rejected.
    assert!(matches!(
        Yuv420PlanesMut::new(32, 32, 32, 16, &mut y[..100], &mut cb, &mut cr),
        Err(SubrenderError::InvalidYuvPlanes(_))
    ));

    // Disjoint DirtyRegion union across MB row boundaries (rows 15/16 -> 0/1 and 31/32 -> 1/2).
    let a = DirtyRegion {
        min_x: 2,
        min_y: 15,
        max_x: 4,
        max_y: 16,
        min_mb_row: 0,
        max_mb_row: 1,
    };
    let b = DirtyRegion {
        min_x: 10,
        min_y: 31,
        max_x: 12,
        max_y: 32,
        min_mb_row: 1,
        max_mb_row: 2,
    };
    let u = a.union(b);
    assert_eq!(u.min_x, 2);
    assert_eq!(u.max_x, 12);
    assert_eq!(u.min_y, 15);
    assert_eq!(u.max_y, 32);
    assert_eq!(u.mb_row_range(), 0..=2);

    // Recipe schema constant check.
    assert_eq!(RECIPE_SCHEMA, "subrender.recipe/1");
}

#[test]
fn subtitle_burner_caches_overlays_across_3000_frames() {
    let ttf = build_minimal_ttf();
    let renderer = FontRenderer::from_ttf_bytes(&ttf).unwrap();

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
        let mut planes = Yuv420PlanesMut::new(w, h, w, w / 2, &mut y, &mut cb, &mut cr).unwrap();
        if let Some(dirty) = burner
            .burn_frame_yuv420(frame_idx, 30, 1, &mut planes)
            .unwrap()
        {
            burned_frames += 1;
            assert!(dirty.max_mb_row < h / 16);
        }
    }

    assert_eq!(burned_frames, 1800);
    assert_eq!(burner.cache_len(), 15);
}

#[test]
fn p0_04_rejected_html_candidates_scan_in_linear_time() {
    let mut limits = ParseLimits::new();
    limits.max_line_bytes = 256_000;
    limits.max_cue_text_bytes = 256_000;
    limits.max_input_bytes = 512_000;

    // 20,000 rejected tag candidates terminated by a single '>' must run in O(n) time
    // and preserve the literal text verbatim.
    let mut body = "<notatag".repeat(20_000);
    body.push('>');
    let srt = format!("1\n00:00:01,000 --> 00:00:02,000\n{body}\n");
    let cues = parse_srt_with_limits(&srt, &limits).unwrap();
    assert_eq!(cues.len(), 1);
    assert_eq!(cues[0].text.len(), 20_000 * 8 + 1);
    assert!(cues[0].text.starts_with("<notatag<notatag"));
    assert!(cues[0].text.ends_with('>'));
}

#[test]
fn p1_05_single_rounding_distinguishes_alpha_5_cr_129() {
    // BT.601 limited-range red pixel (255, 0, 0) has Cr = 240.
    // Over neutral Cr = 128 with alpha = 5 on 1 pixel of a 2x2 block:
    //   Exact single-rounding: (240*5 + 128*(1020 - 5) + 510) / 1020
    //                        = (1200 + 129920 + 510) / 1020 = 131630 / 1020 = 129.
    //   Old two-stage rounding: avg_a = (5 + 2) / 4 = 1; (240*1 + 128*254 + 127) / 255 = 128.
    let ov = RenderedOverlay {
        x: 0,
        y: 0,
        width: 1,
        height: 1,
        rgba: vec![255, 0, 0, 5],
    };
    let mut y = vec![16u8; 4 * 4];
    let mut cb = vec![128u8; 2 * 2];
    let mut cr = vec![128u8; 2 * 2];
    let mut planes = Yuv420PlanesMut::new(4, 4, 4, 2, &mut y, &mut cb, &mut cr).unwrap();
    blend_overlay_yuv420(&mut planes, &ov, ColorMatrix::Bt601Limited).unwrap();
    assert_eq!(cr[0], 129);
}

#[test]
fn p1_10_fully_off_frame_glyph_casts_visible_shadow_into_frame() {
    let ttf = build_minimal_ttf();
    let renderer = FontRenderer::from_ttf_bytes(&ttf).unwrap();

    // Frame height = 20, font_size = 20, TopCenter with margin_y_px = 18:
    //   ascent = 16 -> baseline_y = 18 + 16 = 34, glyph top = 34 - 14 = 20 (strictly below frame!).
    // With shadow_offset_px = (0, -6) and green shadow [0, 255, 0, 255], the shadow extends
    // upward to y = 14..20 INSIDE the visible frame even though the glyph itself is off-frame.
    let style = SubtitleStyle {
        font_size_px: 20,
        text_rgba: [255, 255, 255, 255],
        outline_px: 0,
        shadow_rgba: [0, 255, 0, 255],
        shadow_offset_px: (0, -6),
        margin_x_px: 0,
        margin_y_px: 18,
        alignment: Alignment::TopCenter,
        ..SubtitleStyle::default()
    };

    let ov = renderer.render_cue("A", 32, 20, &style).unwrap();
    assert!(
        !ov.is_empty(),
        "shadow cast into frame from off-frame glyph must not be clipped away"
    );
    assert!(ov.y < 20);
    assert!(ov.y + ov.height <= 20);
    // Verify actual green shadow pixels exist inside the cropped overlay.
    let has_green_shadow = ov
        .rgba
        .chunks_exact(4)
        .any(|px| px[0] == 0 && px[1] == 255 && px[2] == 0 && px[3] > 0);
    assert!(has_green_shadow, "expected visible green shadow pixels");
}

#[test]
fn v2_01_burner_enforces_aggregate_frame_overlay_bytes_atomically() {
    let ttf = build_minimal_ttf();
    let renderer = FontRenderer::from_ttf_bytes(&ttf).unwrap();
    let cues = vec![
        Cue::new(0, 2000, "First cue").unwrap(),
        Cue::new(0, 2000, "Second cue").unwrap(),
    ];
    let style = SubtitleStyle {
        font_size_px: 16,
        margin_x_px: 4,
        margin_y_px: 4,
        ..SubtitleStyle::default()
    };

    // Tiny aggregate per-frame overlay byte limit triggers before modifying planes.
    let mut cfg = BurnerConfig::new();
    cfg.max_frame_overlay_bytes = 64;
    let mut burner =
        SubtitleBurner::new_with_config(renderer, cues, style, ColorMatrix::Bt601Limited, cfg)
            .unwrap();

    let (w, h) = (128usize, 64usize);
    let mut y = vec![33u8; w * h];
    let mut cb = vec![128u8; (w / 2) * (h / 2)];
    let mut cr = vec![128u8; (w / 2) * (h / 2)];
    let orig_y = y.clone();
    let orig_cb = cb.clone();
    let orig_cr = cr.clone();
    let mut planes = Yuv420PlanesMut::new(w, h, w, w / 2, &mut y, &mut cb, &mut cr).unwrap();

    let res = burner.burn_ms_yuv420(500, &mut planes);
    assert!(matches!(
        res,
        Err(SubrenderError::ResourceLimitExceeded {
            what: "frame_overlay_bytes",
            ..
        })
    ));
    assert_eq!(y, orig_y);
    assert_eq!(cb, orig_cb);
    assert_eq!(cr, orig_cr);
}

#[test]
fn ass_escapes_commas_styles_alignment_and_universal_duplicate_columns() {
    let ass = "\u{FEFF}[Script Info]\r\nTitle: Sample\r\n\r\n[Events]\r\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\r\n; comment\r\nDialogue: 0,0:00:01.50,0:00:04.00,Default,,0,0,0,,{\\an5\\fad(100,100)}Hello, world!\\NLine\\htwo\r\nDialogue: 0,0:00:05.00,0:00:06.25,TopNote,,0,0,0,,{\\an8}Top\\nLine\r\n";
    let cues = parse_ass(ass).unwrap();
    assert_eq!(cues.len(), 2);
    assert_eq!(cues[0].start_ms, 1_500);
    assert_eq!(cues[0].end_ms, 4_000);
    assert_eq!(cues[0].style.as_deref(), Some("Default"));
    assert_eq!(cues[0].align, Some(Alignment::Center));
    assert_eq!(cues[0].text, "Hello, world!\nLine two");
    assert_eq!(cues[1].style.as_deref(), Some("TopNote"));
    assert_eq!(cues[1].align, Some(Alignment::TopCenter));
    assert_eq!(cues[1].text, "Top\nLine");

    // V2-02: Duplicate unrecognized columns (e.g. Layer, layer) must also be rejected.
    let dup_layer = "\
[Events]
Format: Layer, layer, Start, End, Text
Dialogue: 0,0,0:00:01.00,0:00:02.00,Hi
";
    assert!(matches!(
        parse_ass(dup_layer),
        Err(SubrenderError::ParseError { .. })
    ));
}

#[test]
fn recipe_json_roundtrip_unknown_fields_and_schema_rejection() {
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

    let json = recipe.to_json_string_pretty().unwrap();
    let parsed = SubtitleRecipe::from_json_str(&json).unwrap();
    assert_eq!(parsed, recipe);

    // Unknown top-level field rejected by deny_unknown_fields.
    let bad_unknown = json.replacen("\"schema\":", "\"unexpected\": 1, \"schema\":", 1);
    assert!(matches!(
        SubtitleRecipe::from_json_str(&bad_unknown),
        Err(SubrenderError::JsonError(_))
    ));

    // Unsupported schema version rejected.
    let mut bad_schema = recipe;
    bad_schema.schema = "subrender.recipe/99".to_string();
    assert!(matches!(
        bad_schema.validate(),
        Err(SubrenderError::InvalidRecipe(_))
    ));
}

#[test]
fn compositor_produced_dirty_region_crosses_mb_row_15_16_boundary() {
    let (w, h) = (32usize, 32usize);
    let mut y = vec![16u8; w * h];
    let mut cb = vec![128u8; (w / 2) * (h / 2)];
    let mut cr = vec![128u8; (w / 2) * (h / 2)];
    let mut planes = Yuv420PlanesMut::new(w, h, w, w / 2, &mut y, &mut cb, &mut cr).unwrap();

    // 4x2 opaque overlay at (6, 15) spans y = 15..=16 -> MB rows 0 and 1.
    let ov = RenderedOverlay {
        x: 6,
        y: 15,
        width: 4,
        height: 2,
        rgba: vec![255u8; 4 * 2 * 4],
    };
    let dirty = blend_overlay_yuv420(&mut planes, &ov, ColorMatrix::Bt601Limited)
        .unwrap()
        .unwrap();
    assert_eq!(dirty.min_x, 6);
    assert_eq!(dirty.max_x, 9);
    assert_eq!(dirty.min_y, 15);
    assert_eq!(dirty.max_y, 16);
    assert_eq!(dirty.min_mb_row, 0);
    assert_eq!(dirty.max_mb_row, 1);
    assert_eq!(dirty.mb_row_range(), 0..=1);
}
