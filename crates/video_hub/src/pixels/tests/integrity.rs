//! 议题 #71：采集入口必须拒收不完整的 MJPG，且不误拒完整帧。全部使用合成图像。
use super::*;

fn synthetic_jpeg(width: u32, height: u32, quality: u8) -> Vec<u8> {
    let rgb: Vec<u8> = (0..width * height * 3)
        .map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8)
        .collect();
    let mut jpeg = Vec::new();
    JpegEncoder::new_with_quality(&mut jpeg, quality)
        .encode(&rgb, width, height, ExtendedColorType::Rgb8)
        .unwrap();
    assert_eq!(jpeg[jpeg.len() - 2..], [0xff, 0xd9]);
    jpeg
}

/// SOS 段之后第一个熵编码字节的位置。
fn scan_start(jpeg: &[u8]) -> usize {
    let sos = jpeg.windows(2).position(|w| w == [0xff, 0xda]).unwrap();
    sos + 2 + usize::from(u16::from_be_bytes([jpeg[sos + 2], jpeg[sos + 3]]))
}

fn accepted(jpeg: &[u8]) -> bool {
    parse_mjpg(jpeg).is_ok()
}

/// 最小反例：帧头完整，但只剩文件头、中途截断或仅缺结束标记。
#[test]
fn truncated_mjpg_with_valid_header_is_rejected_at_capture_entry() {
    let jpeg = synthetic_jpeg(64, 48, 80);
    let start = scan_start(&jpeg);
    for (name, len) in [
        ("只剩文件头", start),
        ("中途截断", (start + jpeg.len()) / 2),
        ("仅缺结束标记", jpeg.len() - 2),
        ("结束标记只到一半", jpeg.len() - 1),
    ] {
        assert!(!accepted(&jpeg[..len]), "{name}：残帧被当作完整帧接收");
    }
}

/// 任意位置截断都不可接收，任意完整帧都可接收。
#[test]
fn every_proper_prefix_is_rejected_and_every_complete_frame_is_accepted() {
    for (width, height) in [(1, 1), (7, 5), (33, 17)] {
        for quality in [10, 80, 100] {
            let jpeg = synthetic_jpeg(width, height, quality);
            assert!(accepted(&jpeg), "{width}x{height} q={quality}");
            for len in 0..jpeg.len() {
                assert!(
                    !accepted(&jpeg[..len]),
                    "{width}x{height} q={quality} len={len}"
                );
            }
        }
    }
}

#[test]
fn padding_after_end_marker_is_accepted_but_does_not_complete_a_truncated_frame() {
    let jpeg = synthetic_jpeg(64, 48, 80);
    for padding in [
        &[0u8; 1][..],
        &[0; 4096],
        &[0xff; 7],
        &[0xff, 0xd8, 0x12, 0xff],
    ] {
        assert!(accepted(&[&jpeg, padding].concat()));
    }
    // 驱动按固定长度补零或补 FF 时，缺结束标记仍要被发现。
    for fill in [0u8, 0xff] {
        let mut cut = jpeg.clone();
        let len = jpeg.len();
        cut[len / 2..].fill(fill);
        assert!(!accepted(&cut), "fill={fill:#x}");
    }
    // 残帧后面紧跟下一帧，不能借用下一帧的结束标记。
    assert!(!accepted(&[&jpeg[..jpeg.len() / 2], &jpeg].concat()));
}

/// 缩略图自带完整的开头和结束标记，只能按所在段的长度跳过。
#[test]
fn embedded_thumbnail_end_marker_does_not_hide_truncation() {
    let jpeg = synthetic_jpeg(64, 48, 80);
    let thumbnail = synthetic_jpeg(8, 8, 80);
    let mut app1 = vec![0xff, 0xe1];
    app1.extend(u16::try_from(thumbnail.len() + 2).unwrap().to_be_bytes());
    app1.extend(&thumbnail);
    let framed = [&jpeg[..2], &app1, &jpeg[2..]].concat();
    assert!(accepted(&framed));
    for len in [
        2 + app1.len(),
        2 + app1.len() + scan_start(&jpeg) - 2,
        framed.len() - 2,
    ] {
        assert!(!accepted(&framed[..len]), "len={len}");
    }
}

/// 只检查标记结构：重启标记、转义字节、标记前的填充和多次扫描都不算结束。
#[test]
fn marker_walk_handles_restart_stuffing_fill_and_multiple_scans() {
    let head = [0xff, 0xd8, 0xff, 0xda, 0x00, 0x02];
    let end = [0xff, 0xd9];
    let table = [0xff, 0xc4, 0x00, 0x04, 0xff, 0xd9];
    let scan = [0x11, 0xff, 0x00, 0x22, 0xff, 0xd0, 0x33, 0xff, 0xd7, 0x44];
    let next_scan = [0xff, 0xda, 0x00, 0x02, 0x55];
    let ok = [&head[..], &scan, &table, &next_scan, &[0xff], &end].concat();
    assert!(jpeg_reaches_end(&ok));
    for len in 0..ok.len() {
        assert!(!jpeg_reaches_end(&ok[..len]), "len={len}");
    }
    // 熵编码数据以转义的 FF 开头仍算有数据；没有任何数据则不算。
    assert!(jpeg_reaches_end(&[&head[..], &[0xff, 0x00], &end].concat()));
    assert!(!jpeg_reaches_end(&[&head[..], &end].concat()));
    assert!(!jpeg_reaches_end(&[0xff, 0xd8, 0xff, 0xd9]));
}

/// 文件头受损但结束标记仍在：容错解码会接受并补灰，采集入口必须返回 `InvalidFrame`。
#[test]
fn damaged_header_with_end_marker_is_rejected_at_capture_entry() {
    let jpeg = synthetic_jpeg(64, 48, 80);
    let damaged = damaged_header_jpeg(&jpeg);
    assert!(jpeg_reaches_end(&damaged));
    let tolerant = Pixels::from_image(&damaged, Some(ImageFormat::Jpeg)).unwrap();
    assert!(tolerant.bytes.ends_with(&[128, 128, 128, 255].repeat(64)));
    // 标记齐全但没有任何表和尺寸，容错解码同样失败，错误值也要统一。
    let headerless = [0xff, 0xd8, 0xff, 0xda, 0x00, 0x02, 0x11, 0xff, 0xd9];
    assert!(jpeg_reaches_end(&headerless));
    for sample in [&damaged[..], &headerless] {
        assert_eq!(parse_mjpg(sample).err(), Some(VideoError::InvalidFrame));
    }
}

/// 去掉 `skip` 段，并把 `insert` 放到文件开头标记之后。
fn rebuild_header(jpeg: &[u8], skip: &[u8], insert: &[u8]) -> Vec<u8> {
    let mut out = [&jpeg[..2], insert].concat();
    let mut pos = 2;
    while jpeg[pos + 1] != 0xda {
        let end = pos + 2 + usize::from(u16::from_be_bytes([jpeg[pos + 2], jpeg[pos + 3]]));
        if !skip.contains(&jpeg[pos + 1]) {
            out.extend(&jpeg[pos..end]);
        }
        pos = end;
    }
    out.extend(&jpeg[pos..]);
    out
}

/// 拒收受损文件头时不能误伤合法但少见的头部。每种都要能进入采集入口，并与原图解出相同像素。
#[test]
fn uncommon_but_valid_headers_are_accepted_and_decode_identically() {
    let color = synthetic_jpeg(64, 48, 80);
    let luma: Vec<u8> = (0..64 * 48).map(|i| (i * 29) as u8).collect();
    let mut gray = Vec::new();
    JpegEncoder::new_with_quality(&mut gray, 80)
        .encode(&luma, 64, 48, ExtendedColorType::L8)
        .unwrap();
    let avi1 = [&[0xff, 0xe0, 0x00, 0x10][..], b"AVI1\0", &[0; 9]].concat();
    // 段内容里的结束标记、注释段、值为零的重启间隔，以及标记前的 FF 填充。
    let extras = [
        &[0xff, 0xef, 0x00, 0x06, 0xff, 0xd9, 0xff, 0xd9][..],
        &[0xff, 0xfe, 0x00, 0x04, 0x68, 0x69],
        &[0xff, 0xdd, 0x00, 0x04, 0x00, 0x00],
        &[0xff; 9],
    ]
    .concat();
    for (kind, jpeg) in [("彩色", color), ("灰度", gray)] {
        let expected = materialize(&jpeg, 64, 48).unwrap();
        for (name, skip, insert) in [
            ("原样", &[][..], &[][..]),
            ("省略 DHT", &[0xc4], &[]),
            ("省略 DHT 和 JFIF", &[0xc4, 0xe0], &[]),
            ("AVI1 且省略 DHT", &[0xc4, 0xe0], &avi1),
            ("附加段与填充", &[], &extras),
        ] {
            let sample = rebuild_header(&jpeg, skip, insert);
            assert!(
                matches!(
                    parse_mjpg(&sample),
                    Ok(CapturedPixels::Jpeg {
                        width: 64,
                        height: 48,
                        ..
                    })
                ),
                "{kind} {name}：合法帧被拒收"
            );
            let frame = materialize(&sample, 64, 48).unwrap_or_else(|| panic!("{kind} {name}"));
            assert_eq!(frame.bytes, expected.bytes, "{kind} {name}");
        }
    }
}

fn materialize(jpeg: &[u8], width: u32, height: u32) -> Option<Arc<RawFrame>> {
    PendingJpeg::new("test", 1, 1, 1, width, height, Arc::from(jpeg)).materialize()
}

/// 中间丢数据但结束标记仍在：回调里的标记检查发现不了，读取像素时必须拒绝，不能补灰。
#[test]
fn strict_materialize_rejects_loss_that_keeps_the_end_marker() {
    let jpeg = synthetic_jpeg(64, 48, 80);
    let start = scan_start(&jpeg);
    let cut = [&jpeg[..start + 40], &jpeg[jpeg.len() - 2..]].concat();
    assert!(accepted(&cut));
    assert!(materialize(&cut, 64, 48).is_none());
    assert!(materialize(&jpeg, 64, 48).is_some());
}

#[test]
fn grayscale_frames_still_materialize_like_image() {
    let luma: Vec<u8> = (0..19 * 13).map(|i| (i * 29) as u8).collect();
    let mut jpeg = Vec::new();
    JpegEncoder::new_with_quality(&mut jpeg, 80)
        .encode(&luma, 19, 13, ExtendedColorType::L8)
        .unwrap();
    assert!(accepted(&jpeg));
    let expected = Pixels::from_image(&jpeg, Some(ImageFormat::Jpeg)).unwrap();
    assert_eq!(materialize(&jpeg, 19, 13).unwrap().bytes, expected.bytes);
}

#[test]
#[ignore = "1080p 完整性检查耗时，请以 --release --ignored --nocapture 运行"]
fn bench_mjpg_integrity_check_1080p() {
    use std::hint::black_box;
    // 与其他 1080p 采集基准同口径的渐变画面，另以噪点画面覆盖远大于实机的数据量。
    let mut smooth = Vec::new();
    let rgb: Vec<u8> = (0..1920 * 1080 * 3)
        .map(|i| (i / 23 + i / 5760) as u8)
        .collect();
    JpegEncoder::new_with_quality(&mut smooth, 80)
        .encode(&rgb, 1920, 1080, ExtendedColorType::Rgb8)
        .unwrap();
    for jpeg in [smooth, synthetic_jpeg(1920, 1080, 30)] {
        let median = |work: &dyn Fn()| {
            let mut us: Vec<f64> = (0..201)
                .map(|_| {
                    let start = Instant::now();
                    work();
                    start.elapsed().as_secs_f64() * 1e6
                })
                .collect();
            us.sort_by(f64::total_cmp);
            us[us.len() / 2]
        };
        let check = median(&|| assert!(black_box(jpeg_reaches_end(black_box(&jpeg)))));
        let entry = median(&|| assert!(black_box(parse_mjpg(black_box(&jpeg))).is_ok()));
        let decode = median(&|| assert!(black_box(decode_jpeg_rgba(black_box(&jpeg))).is_some()));
        println!(
            "bytes={} decode_median_us={decode:.1} check_median_us={check:.1} entry_median_us={entry:.1}",
            jpeg.len()
        );
    }
}
