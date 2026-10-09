use criterion::{Criterion, criterion_group, criterion_main};
use glance_imaging::decode::decode_still;
use glance_imaging::thumb::make_thumbnail;
use std::path::PathBuf;

/// Creates a deterministic test set: a 12 MP JPEG and a 2 MP PNG.
fn fixtures() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let dir = tempfile::tempdir().expect("tempdir");
    let jpg = dir.path().join("12mp.jpg");
    let img = image::RgbImage::from_fn(4000, 3000, |x, y| {
        image::Rgb([(x * 7 % 256) as u8, (y * 3 % 256) as u8, ((x + y) % 256) as u8])
    });
    img.save(&jpg).expect("save jpg");
    let png = dir.path().join("2mp.png");
    let img = image::RgbaImage::from_fn(1600, 1200, |x, y| {
        image::Rgba([(x % 256) as u8, (y % 256) as u8, 90, 255])
    });
    img.save(&png).expect("save png");
    (dir, jpg, png)
}

fn bench(c: &mut Criterion) {
    let (_dir, jpg, png) = fixtures();
    let mut g = c.benchmark_group("decode");
    g.sample_size(10);
    g.bench_function("jpeg_12mp_full", |b| {
        b.iter(|| decode_still(&jpg, None).expect("decode"))
    });
    g.bench_function("jpeg_12mp_fit_2560", |b| {
        b.iter(|| decode_still(&jpg, Some(2560)).expect("decode"))
    });
    g.bench_function("png_2mp_full", |b| b.iter(|| decode_still(&png, None).expect("decode")));
    g.bench_function("thumb_jpeg_12mp_320", |b| {
        b.iter(|| make_thumbnail(&jpg, 320).expect("thumb"))
    });
    g.finish();
}

criterion_group!(benches, bench);
criterion_main!(benches);
