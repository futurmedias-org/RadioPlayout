//! Le texte est identique, au pixel pres, a celui du vrai Avalonia (image produite par `tools/reference-ui`).

use std::path::{Path, PathBuf};

use radio_ui::text::FontFace;
use skia_safe::{AlphaType, Color, ColorType, Data, Image, ImageInfo, Paint, Surface, image::CachingHint};

const WIDTH: i32 = 400;
const HEIGHT: i32 = 240;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).to_owned()
}

fn face(file: &str) -> FontFace {
    let path = root().join("../../../src/Client/Radio.Client.Desktop/Design/Fonts").join(file);
    FontFace::new(std::fs::read(path).unwrap()).unwrap()
}

fn pixels(image: &Image) -> Vec<[u8; 4]> {
    let info = ImageInfo::new((WIDTH, HEIGHT), ColorType::RGBA8888, AlphaType::Unpremul, None);
    let mut bytes = vec![0; (WIDTH * HEIGHT * 4) as usize];
    assert!(image.read_pixels(&info, &mut bytes, (WIDTH * 4) as usize, (0, 0), CachingHint::Allow));
    bytes.as_chunks::<4>().0.to_vec()
}

#[test]
fn text_is_identical_to_avalonia_to_the_pixel() {
    let mut surface = Surface::new_raster_n32_premul((WIDTH, HEIGHT)).unwrap();
    let canvas = surface.canvas();
    let background = [0x10, 0x14, 0x1c, 0xff];
    canvas.clear(Color::from_rgb(0x10, 0x14, 0x1c));

    // Les quatre lignes de tests/golden/texte.axaml, posees la ou Avalonia les a mises (tests/golden/texte.layout).
    let lines = [
        ("Inter-Bold.ttf", 24.0, 0.0, Color::WHITE, 10, 30, "Blinding Lights"),
        (
            "Inter-Regular.ttf",
            13.0,
            0.0,
            Color::from_rgb(0xc9, 0xd0, 0xdc),
            40,
            16,
            "Programmation · été, à l’antenne AV To",
        ),
        (
            "Inter-SemiBold.ttf",
            11.0,
            1.0,
            Color::from_rgb(0x8a, 0x93, 0xa3),
            56,
            14,
            "HEURE FIXE",
        ),
        ("JetBrainsMono-SemiBold.ttf", 64.0, 0.0, Color::WHITE, 70, 85, "-2:26"),
    ];
    for (file, size, spacing, color, top, height, text) in lines {
        let face = face(file);
        let metrics = face.metrics();
        assert_eq!(
            ((metrics.descent - metrics.ascent + metrics.line_gap) * size).ceil() as i32,
            height,
            "hauteur de ligne de {file}"
        );
        let run = face.shape(text, size, spacing);
        let mut paint = Paint::default();
        paint.set_anti_alias(true).set_color(color);
        face.draw(
            canvas,
            &run,
            10.0,
            f64::from(top) + (metrics.line_gap / 2.0 - metrics.ascent) * size,
            &paint,
        );
    }

    let reference = std::fs::read(root().join("tests/golden/texte.png")).unwrap();
    let (drawn, expected) = (
        pixels(&surface.image_snapshot()),
        pixels(&Image::from_encoded(Data::new_copy(&reference)).unwrap()),
    );
    for (_, _, _, _, top, height, text) in lines {
        let rows = (top * WIDTH) as usize..((top + height) * WIDTH) as usize;
        let inked = expected[rows.clone()].iter().filter(|p| **p != background).count();
        assert!(inked > 100, "« {text} » absent de la reference");
        let different = drawn[rows.clone()].iter().zip(&expected[rows]).filter(|(a, b)| a != b).count();
        assert_eq!(different, 0, "« {text} » : {different} pixels different sur {inked}");
    }
}
