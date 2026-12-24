//! 使用独立 OpenCV 4.10 样本和已知布局验证公共契约。

use vision_ops::{pixel::*, template::*};

fn rect(x: u32, y: u32, width: u32, height: u32) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}
fn plane(offset: usize, stride: usize) -> Plane {
    Plane { offset, stride }
}

#[test]
fn bgra_padding_offset_and_gray_formula() {
    let bytes = [
        99, 33, 11, 215, 41, 1, 2, 3, 4, 88, 77, 20, 30, 40, 50, 9, 179, 93, 91,
    ];
    let view = ImageView::new(&bytes, 2, 2, PixelFormat::Bgra8, plane(1, 10), None).unwrap();
    assert_eq!(
        view.crop_rgba(rect(1, 0, 1, 2)).unwrap().bytes(),
        &[3, 2, 1, 4, 93, 179, 9, 91]
    );
    assert_eq!(
        view.crop_gray(rect(0, 0, 2, 2)).unwrap().bytes(),
        &[75, 2, 32, 134]
    );
    assert_eq!(rgb_to_gray(255, 0, 0), 76);
    assert_eq!(rgb_to_gray(0, 255, 0), 150);
    assert_eq!(rgb_to_gray(0, 0, 255), 29);
    assert_eq!(
        view.crop_rgba(rect(u32::MAX, 0, 3, 1)),
        Err(PixelError::InvalidRegion)
    );
    assert!(ImageView::new(&bytes[..18], 2, 2, PixelFormat::Bgra8, plane(1, 10), None).is_err());
    assert!(ImageView::new(&bytes, 1, 2, PixelFormat::Gray8, plane(usize::MAX, 1), None).is_err());
}

#[test]
fn yuy2_and_nv12_non_aligned_crops_use_source_chroma() {
    let yuy = [
        7, 16, 128, 235, 128, 81, 90, 81, 240, 4, 5, 235, 128, 16, 128, 145, 54, 145, 34,
    ];
    let packed = ImageView::new(&yuy, 4, 2, PixelFormat::Yuy2, plane(1, 10), None).unwrap();
    // yuv 和 OpenCV 的 YUV 固定点系数精度不同。每通道容许 1 个色阶。
    assert_channels_close(
        packed.crop_rgba(rect(1, 0, 2, 2)).unwrap().bytes(),
        &[
            255, 255, 255, 255, 254, 0, 0, 255, 0, 0, 0, 255, 0, 255, 1, 255,
        ],
    );
    assert_eq!(packed.crop_gray(rect(2, 0, 1, 1)).unwrap().bytes(), &[76]);

    let nv12 = [
        0, 0, 16, 235, 81, 81, 91, 92, 235, 16, 81, 81, 94, 95, 16, 235, 145, 145, 96, 97, 128,
        128, 90, 240, 31, 32, 33, 128, 128, 54, 34,
    ];
    let planar = ImageView::new(
        &nv12,
        4,
        3,
        PixelFormat::Nv12,
        plane(2, 6),
        Some(plane(20, 7)),
    )
    .unwrap();
    assert_channels_close(
        planar.crop_rgba(rect(1, 1, 2, 2)).unwrap().bytes(),
        &[
            0, 0, 0, 255, 254, 0, 0, 255, 255, 255, 255, 255, 0, 255, 1, 255,
        ],
    );
    assert_channels_close(
        planar.crop_gray(rect(2, 2, 2, 1)).unwrap().bytes(),
        &[150, 150],
    );
}

fn assert_channels_close(actual: &[u8], reference: &[u8]) {
    assert_eq!(actual.len(), reference.len());
    assert!(
        actual
            .iter()
            .zip(reference)
            .all(|(&a, &b)| a.abs_diff(b) <= 1),
        "{actual:?} vs {reference:?}"
    );
}

#[test]
fn hsv_wrap_white_components_and_codec() {
    assert_eq!(rgb_to_hsv(255, 0, 5), [179, 255, 255]);
    assert_eq!(rgb_to_hsv(255, 0, 3), [0, 255, 255]);
    assert_eq!(rgb_to_hsv(17, 123, 242), [106, 237, 242]);
    assert_eq!(rgb_to_hsv(12, 12, 12), [0, 0, 12]);
    let source = RgbaImage::new(
        3,
        2,
        vec![
            255, 0, 5, 255, 255, 255, 255, 255, 80, 80, 80, 255, 0, 255, 0, 255, 255, 0, 0, 255,
            255, 255, 255, 255,
        ],
    )
    .unwrap();
    let hsv = source.to_hsv();
    let red = hsv
        .mask(HsvRange {
            low: [175, 200, 210],
            high: [4, 255, 255],
        })
        .unwrap();
    assert_eq!(red.bytes(), &[255, 0, 0, 0, 255, 0]);
    assert_eq!(
        connected_components(&red, Connectivity::Eight, 2),
        vec![Component {
            bounds: rect(0, 0, 2, 2),
            area: 2
        }]
    );
    assert_eq!(connected_components(&red, Connectivity::Four, 1).len(), 2);
    let white = hsv
        .mask(HsvRange {
            low: [0, 0, 248],
            high: [179, 3, 255],
        })
        .unwrap();
    assert_eq!(
        connected_components(&white, Connectivity::Eight, 1)[0].bounds,
        rect(1, 0, 2, 2)
    );
    assert_eq!(decode_image(&encode_png(&source).unwrap()).unwrap(), source);
    let solid = RgbaImage::new(8, 8, [60, 70, 85, 255].repeat(64)).unwrap();
    let jpeg = decode_image(&encode_jpeg(&solid, 90).unwrap()).unwrap();
    assert!(
        jpeg.bytes()[0..4]
            .iter()
            .zip([60, 70, 85, 255])
            .all(|(a, b)| a.abs_diff(b) <= 3)
    );
    assert_eq!(source.resize_box(8, 4).unwrap().bytes().len(), 8 * 4 * 4);
}

#[test]
fn ncc_matches_opencv_with_brightness_shift_and_duplicate_shortcut() {
    let samples = [41, 58, 72, 51, 63, 75, 61, 80, 89];
    let gray = |pixels: Vec<u8>| GrayImage::new(3, 3, pixels).unwrap();
    let pattern = gray(samples.to_vec());
    let template = NccTemplate::new(pattern.clone()).unwrap();
    let search = GrayImage::new(
        5,
        4,
        vec![
            25, 53, 73, 90, 12, 32, 55, 85, 75, 22, 50, 65, 105, 73, 49, 15, 30, 38, 50, 30,
        ],
    )
    .unwrap();
    let result = template.find(&search).unwrap();
    assert_eq!((result.x, result.y), (0, 0));
    assert!((result.score - 0.942427).abs() < 1e-5);
    assert_eq!(
        template.find_frame(&search, Some(&search.clone())).unwrap(),
        FrameMatch::DuplicateFrame
    );
    assert_eq!(
        template
            .find(&gray(samples.iter().map(|p| p + 73).collect()))
            .unwrap()
            .score,
        1.0
    );
    assert_eq!(template.find(&gray(vec![200; 9])).unwrap().score, 0.0);
    for data in [vec![0; 9], vec![255; 9], vec![5, 5, 5, 5, 5, 5, 5, 5, 6]] {
        assert!(matches!(
            NccTemplate::new(gray(data)),
            Err(TemplateError::LowTexture { .. })
        ));
    }
    let mut almost = samples;
    for (delta, reference, threshold, above) in [
        (20, 0.90000814, 0.9, true),
        (21, 0.88782424, 0.9, false),
        (23, 0.86108875, 0.85, true),
        (24, 0.84656012, 0.85, false),
    ] {
        almost[0] = samples[0] + delta;
        let score = template.find(&gray(almost.to_vec())).unwrap().score;
        assert!((score - reference).abs() < 1e-5, "{score} vs {reference}");
        assert_eq!(score > threshold, above);
    }
}

fn synthetic_bytes(seed: u32, len: usize) -> Vec<u8> {
    let mut state = seed;
    (0..len)
        .map(|_| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 24) as u8
        })
        .collect()
}

#[test]
fn property_score_map_best_matches_find_bit_for_bit_and_nms_enforces_separation() {
    for seed in 1..=20u32 {
        let sw = 18 + (seed % 7);
        let sh = 16 + (seed % 5);
        let tw = 5 + (seed % 4);
        let th = 4 + (seed % 3);
        let search =
            GrayImage::new(sw, sh, synthetic_bytes(seed * 31, (sw * sh) as usize)).unwrap();
        let tpl =
            GrayImage::new(tw, th, synthetic_bytes(seed * 97 + 7, (tw * th) as usize)).unwrap();
        let template = NccTemplate::new(tpl).unwrap();

        let best_find = template.find(&search).unwrap();
        let map = template.score_map(&search).unwrap();
        assert_eq!(map.width(), sw - tw + 1);
        assert_eq!(map.height(), sh - th + 1);
        let best_map = map.best().unwrap();
        assert_eq!(
            (best_map.x, best_map.y, best_map.score.to_bits()),
            (best_find.x, best_find.y, best_find.score.to_bits()),
            "seed={seed}: score_map().best() must equal find() bit-for-bit"
        );

        for sep in [0u32, 2, 4, 7] {
            let peaks = map.top_k(5, sep);
            assert!(peaks.len() <= 5);
            assert_eq!(peaks[0].x, best_find.x);
            assert_eq!(peaks[0].y, best_find.y);
            for pair in peaks.windows(2) {
                assert!(pair[0].score >= pair[1].score);
            }
            if sep > 0 {
                for i in 0..peaks.len() {
                    for j in (i + 1)..peaks.len() {
                        let dx = peaks[i].x.abs_diff(peaks[j].x);
                        let dy = peaks[i].y.abs_diff(peaks[j].y);
                        assert!(
                            dx >= sep || dy >= sep,
                            "seed={seed} sep={sep}: peaks {:?} and {:?} violated Chebyshev separation",
                            peaks[i],
                            peaks[j]
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn repeated_grid_cells_expose_zero_uniqueness_margin_until_distinct() {
    // 构造包含 3 个完全相同格子的合成网格，验证 top-k 次优峰裕度为 0（防重复网格误锁）。
    let tile_w = 8u32;
    let tile_h = 8u32;
    let tile_data = synthetic_bytes(777, (tile_w * tile_h) as usize);
    let tile = GrayImage::new(tile_w, tile_h, tile_data.clone()).unwrap();
    let template = NccTemplate::new(tile).unwrap();

    let w = 48u32;
    let h = 24u32;
    let mut canvas = vec![40u8; (w * h) as usize];
    let positions = [(4u32, 8u32), (20, 8), (36, 8)];
    for &(ox, oy) in &positions {
        for y in 0..tile_h {
            for x in 0..tile_w {
                canvas[((oy + y) * w + (ox + x)) as usize] = tile_data[(y * tile_w + x) as usize];
            }
        }
    }
    let repeated = GrayImage::new(w, h, canvas.clone()).unwrap();
    let map = template.score_map(&repeated).unwrap();
    let analysis = map.peak_margin(8).unwrap();
    assert_eq!((analysis.best.x, analysis.best.y), (4, 8));
    assert_eq!(analysis.second.map(|m| (m.x, m.y)), Some((20, 8)));
    assert!(
        analysis.margin.unwrap().abs() < 1e-12,
        "identical grid tiles must yield zero uniqueness margin, got {:?}",
        analysis
    );

    // 破坏另外两格，只保留 (20, 8) 完全匹配 -> 唯一性裕度显著大于 0。
    for &(ox, oy) in &[(4u32, 8u32), (36, 8)] {
        for y in 0..tile_h {
            for x in 0..tile_w {
                let idx = ((oy + y) * w + (ox + x)) as usize;
                canvas[idx] = 255 - canvas[idx];
            }
        }
    }
    let unique = GrayImage::new(w, h, canvas).unwrap();
    let unique_map = template.score_map(&unique).unwrap();
    let unique_analysis = unique_map.peak_margin(8).unwrap();
    assert_eq!((unique_analysis.best.x, unique_analysis.best.y), (20, 8));
    assert!(unique_analysis.best.score > 0.9999);
    assert!(unique_analysis.margin.unwrap() > 0.3);

    // 验证 MarginState 三态：NotRequested / NoRunnerUp / Computed。
    assert_eq!(
        unique_map.top_k_with_margin(1, 8).margin,
        MarginState::NotRequested
    );
    assert_eq!(
        unique_map.top_k_with_margin(2, 100).margin,
        MarginState::NoRunnerUp
    );
    assert!(matches!(
        unique_map.top_k_with_margin(2, 8).margin,
        MarginState::Computed(m) if m > 0.3
    ));
}

#[test]
fn property_masked_and_color_masked_templates_are_invariant_to_changing_3d_background() {
    // 合成一个 12x12 的中空高亮框（仅 2px 边框在掩码内，内部 8x8 随 3D 场景剧烈变化）。
    let tw = 12u32;
    let th = 12u32;
    let mut gray_tpl = vec![0u8; (tw * th) as usize];
    let mut gray_mask = vec![0u8; (tw * th) as usize];
    let mut rgba_tpl = vec![0u8; (tw * th * 4) as usize];
    for y in 0..th {
        for x in 0..tw {
            let is_border = x < 2 || x >= tw - 2 || y < 2 || y >= th - 2;
            let idx = (y * tw + x) as usize;
            if is_border {
                gray_mask[idx] = 255;
                // 边框上有梯度纹理以同时支持 ZNCC 和 Similarity。
                let g = if (x + y) % 2 == 0 { 245 } else { 180 };
                gray_tpl[idx] = g;
                rgba_tpl[idx * 4..idx * 4 + 4].copy_from_slice(&[250, 210, 40, 255]);
            }
        }
    }
    let zncc = MaskedTemplate::new_zncc(
        GrayImage::new(tw, th, gray_tpl.clone()).unwrap(),
        GrayImage::new(tw, th, gray_mask.clone()).unwrap(),
    )
    .unwrap();
    let sim = MaskedTemplate::new_similarity(
        GrayImage::new(tw, th, gray_tpl.clone()).unwrap(),
        GrayImage::new(tw, th, gray_mask.clone()).unwrap(),
    )
    .unwrap();
    let color =
        ColorMaskedTemplate::from_alpha(RgbaImage::new(tw, th, rgba_tpl.clone()).unwrap(), 128)
            .unwrap();

    // 在 12 种完全不同的合成背景上叠加高亮框，目标位置得分必须恒为 1.0 且定位精准。
    let sw = 40u32;
    let sh = 32u32;
    let tx = 15u32;
    let ty = 11u32;
    for seed in 1..=12u32 {
        let mut bg_gray = synthetic_bytes(seed * 1009, (sw * sh) as usize);
        let mut bg_rgba = synthetic_bytes(seed * 2027, (sw * sh * 4) as usize);
        for px in bg_rgba.chunks_exact_mut(4) {
            px[3] = 255;
        }
        for y in 0..th {
            for x in 0..tw {
                let m = gray_mask[(y * tw + x) as usize];
                if m != 0 {
                    let s_idx = ((ty + y) * sw + (tx + x)) as usize;
                    let t_idx = (y * tw + x) as usize;
                    bg_gray[s_idx] = gray_tpl[t_idx];
                    bg_rgba[s_idx * 4..s_idx * 4 + 4]
                        .copy_from_slice(&rgba_tpl[t_idx * 4..t_idx * 4 + 4]);
                }
            }
        }
        let s_gray = GrayImage::new(sw, sh, bg_gray).unwrap();
        let s_rgba = RgbaImage::new(sw, sh, bg_rgba).unwrap();

        let hz = zncc.find(&s_gray).unwrap();
        let hs = sim.find(&s_gray).unwrap();
        let hc = color.find(&s_rgba).unwrap();
        assert_eq!((hz.x, hz.y), (tx, ty), "seed={seed} zncc");
        assert!((hz.score - 1.0).abs() < 1e-12, "seed={seed} zncc score");
        assert_eq!((hs.x, hs.y), (tx, ty), "seed={seed} similarity");
        assert!((hs.score - 1.0).abs() < 1e-12, "seed={seed} sim score");
        assert_eq!((hc.x, hc.y), (tx, ty), "seed={seed} color");
        assert!((hc.score - 1.0).abs() < 1e-12, "seed={seed} color score");
    }

    // 校验错误边界：空掩码、尺寸不匹配、纯色 ZNCC 低纹理。
    let empty_mask = GrayImage::new(tw, th, vec![0; (tw * th) as usize]).unwrap();
    let wrong_mask = GrayImage::new(tw + 1, th, vec![255; ((tw + 1) * th) as usize]).unwrap();
    let solid_tpl = GrayImage::new(tw, th, vec![200; (tw * th) as usize]).unwrap();
    assert_eq!(
        MaskedTemplate::new_similarity(solid_tpl.clone(), empty_mask).unwrap_err(),
        TemplateError::EmptyMask
    );
    assert_eq!(
        MaskedTemplate::new_similarity(solid_tpl.clone(), wrong_mask).unwrap_err(),
        TemplateError::MaskSizeMismatch
    );
    assert!(matches!(
        MaskedTemplate::new_zncc(
            solid_tpl.clone(),
            GrayImage::new(tw, th, gray_mask.clone()).unwrap()
        ),
        Err(TemplateError::LowTexture { .. })
    ));
    // 纯色高亮框使用 Similarity 仍可构造并精确匹配。
    let solid_sim =
        MaskedTemplate::new_similarity(solid_tpl, GrayImage::new(tw, th, gray_mask).unwrap())
            .unwrap();
    assert!(solid_sim.active_pixels() > 0);
}

#[test]
fn edge_template_locates_highlight_frame_across_brightness_shifts() {
    let tw = 16u32;
    let th = 16u32;
    let draw_box = |buf: &mut [u8], w: u32, ox: u32, oy: u32, border_val: u8| {
        for y in 2..th - 2 {
            for x in 2..tw - 2 {
                let on_edge = x == 2 || x == tw - 3 || y == 2 || y == th - 3;
                if on_edge {
                    buf[((oy + y) * w + (ox + x)) as usize] = border_val;
                }
            }
        }
    };
    let mut tpl_buf = vec![30u8; (tw * th) as usize];
    draw_box(&mut tpl_buf, tw, 0, 0, 230);
    let tpl = GrayImage::new(tw, th, tpl_buf).unwrap();
    let edge_tpl = EdgeTemplate::new(&tpl, None).unwrap();

    // 在不同亮度底色上绘制同样几何的亮边框，边缘匹配应稳定定位。
    for &(bg, fg) in &[(20u8, 220u8), (80, 250), (190, 20)] {
        let sw = 48u32;
        let sh = 40u32;
        let mut s_buf = vec![bg; (sw * sh) as usize];
        draw_box(&mut s_buf, sw, 19, 13, fg);
        let search = GrayImage::new(sw, sh, s_buf).unwrap();
        let peaks = edge_tpl.find_top_k(&search, 2, 8).unwrap();
        assert_eq!((peaks[0].x, peaks[0].y), (19, 13), "bg={bg} fg={fg}");
        assert!(peaks[0].score > 0.95, "bg={bg} fg={fg}: {:?}", peaks[0]);
    }
}
