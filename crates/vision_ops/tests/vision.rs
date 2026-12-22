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
