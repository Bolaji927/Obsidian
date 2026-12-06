//! The calendar export's pages, drawn: the core writes each month as SVG, and this turns it into a
//! PNG or into the pages of a PDF, with resvg (which Slint already builds in).
//!
//! The PDF holds each page as one image at print resolution: simple, the same on every system, and
//! any script the system's fonts cover prints as it shows.

use std::io::Write as _;
use std::sync::OnceLock;

use resvg::{tiny_skia, usvg};

/// Print resolution for the PDF and PNG, in dots per inch.
pub const DPI: f32 = 200.0;

/// The system's fonts, loaded once.
fn fonts() -> &'static std::sync::Arc<usvg::fontdb::Database> {
    static FONTS: OnceLock<std::sync::Arc<usvg::fontdb::Database>> = OnceLock::new();
    FONTS.get_or_init(|| {
        let mut db = usvg::fontdb::Database::new();
        db.load_system_fonts();
        db.set_sans_serif_family(sans_family(&db));
        std::sync::Arc::new(db)
    })
}

/// The first sans-serif family this system has, for text whose fonts are all missing.
fn sans_family(db: &usvg::fontdb::Database) -> String {
    let have = |name: &str| db.faces().any(|f| f.families.iter().any(|(family, _)| family == name));
    [
        "Inter",
        "Helvetica Neue",
        "Helvetica",
        "Arial",
        "Segoe UI",
        "DejaVu Sans",
        "Noto Sans",
        "Cantarell",
        "Liberation Sans",
    ]
    .into_iter()
    .find(|name| have(name))
    .unwrap_or("DejaVu Sans")
    .to_string()
}

fn tree(svg: &str) -> Result<usvg::Tree, String> {
    let options = usvg::Options { fontdb: fonts().clone(), ..Default::default() };
    usvg::Tree::from_str(svg, &options).map_err(|e| format!("The page couldn't be drawn: {e}"))
}

/// The page drawn `width` pixels wide.
pub fn pixmap(svg: &str, width: u32) -> Result<tiny_skia::Pixmap, String> {
    let tree = tree(svg)?;
    let size = tree.size();
    let scale = width as f32 / size.width();
    let height = (size.height() * scale).ceil() as u32;
    let mut pixmap = tiny_skia::Pixmap::new(width.max(1), height.max(1)).ok_or("The page is too large to draw.")?;
    pixmap.fill(tiny_skia::Color::WHITE);
    resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale), &mut pixmap.as_mut());
    Ok(pixmap)
}

/// The page's size in points, from its view box.
fn points(svg: &str) -> Result<(f32, f32), String> {
    let size = tree(svg)?.size();
    // usvg reads the page's width and height (millimeters or inches) as pixels at 96 per inch.
    Ok((size.width() * 72.0 / 96.0, size.height() * 72.0 / 96.0))
}

/// The page as a PNG at print resolution.
pub fn png(svg: &str) -> Result<Vec<u8>, String> {
    let (w, _) = points(svg)?;
    let pixmap = pixmap(svg, (w / 72.0 * DPI).round() as u32)?;
    pixmap.encode_png().map_err(|e| format!("The PNG couldn't be written: {e}"))
}

/// The pages as a PDF, one image per page.
pub fn pdf(pages: &[String]) -> Result<Vec<u8>, String> {
    let mut images = vec![];
    for svg in pages {
        let (w, h) = points(svg)?;
        let pixmap = pixmap(svg, (w / 72.0 * DPI).round() as u32)?;
        let mut rgb = Vec::with_capacity((pixmap.width() * pixmap.height() * 3) as usize);
        for pixel in pixmap.pixels() {
            let color = pixel.demultiply();
            rgb.extend([color.red(), color.green(), color.blue()]);
        }
        let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(&rgb).map_err(|e| e.to_string())?;
        let data = encoder.finish().map_err(|e| e.to_string())?;
        images.push((w, h, pixmap.width(), pixmap.height(), data));
    }
    Ok(write_pdf(&images))
}

/// A PDF of pages that each show one image: `(width pt, height pt, pixels wide, pixels high, zlib RGB)`.
fn write_pdf(pages: &[(f32, f32, u32, u32, Vec<u8>)]) -> Vec<u8> {
    let mut out: Vec<u8> = b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n".to_vec();
    let mut offsets: Vec<usize> = vec![];
    let mut object = |out: &mut Vec<u8>, number: usize, body: &[u8]| {
        if offsets.len() < number {
            offsets.resize(number, 0);
        }
        offsets[number - 1] = out.len();
        out.extend(format!("{number} 0 obj\n").as_bytes());
        out.extend(body);
        out.extend(b"\nendobj\n");
    };
    // 1 catalog, 2 page tree, then per page: page, content, image.
    let kids: Vec<String> = (0..pages.len()).map(|i| format!("{} 0 R", 3 + i * 3)).collect();
    object(&mut out, 1, b"<< /Type /Catalog /Pages 2 0 R >>");
    object(&mut out, 2, format!("<< /Type /Pages /Kids [{}] /Count {} >>", kids.join(" "), pages.len()).as_bytes());
    for (i, (w, h, pw, ph, data)) in pages.iter().enumerate() {
        let (page, content, image) = (3 + i * 3, 4 + i * 3, 5 + i * 3);
        object(
            &mut out,
            page,
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {w:.2} {h:.2}] /Resources << /XObject << /Im0 {image} 0 R >> >> /Contents {content} 0 R >>"
            )
            .as_bytes(),
        );
        let draw = format!("q {w:.2} 0 0 {h:.2} 0 0 cm /Im0 Do Q");
        object(&mut out, content, format!("<< /Length {} >>\nstream\n{draw}\nendstream", draw.len()).as_bytes());
        let mut body = format!(
            "<< /Type /XObject /Subtype /Image /Width {pw} /Height {ph} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /FlateDecode /Length {} >>\nstream\n",
            data.len()
        )
        .into_bytes();
        body.extend(data);
        body.extend(b"\nendstream");
        object(&mut out, image, &body);
    }
    let xref = out.len();
    let count = offsets.len() + 1;
    out.extend(format!("xref\n0 {count}\n0000000000 65535 f \n").as_bytes());
    for offset in &offsets {
        out.extend(format!("{offset:010} 00000 n \n").as_bytes());
    }
    out.extend(format!("trailer\n<< /Size {count} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="297mm" height="210mm" viewBox="0 0 842 595"><rect width="842" height="595" fill="#fff"/><rect x="10" y="10" width="100" height="50" fill="#5E5CE6"/><text x="20" y="100" font-size="20">December 日本語</text></svg>"##;

    #[test]
    fn pages_draw_at_print_size() {
        let (w, h) = points(PAGE).unwrap();
        assert!((w - 841.9).abs() < 1.0 && (h - 595.3).abs() < 1.0, "{w} × {h}");
        let pixmap = pixmap(PAGE, 842).unwrap();
        assert_eq!(pixmap.width(), 842);
        let blue = pixmap.pixel(50, 30).unwrap();
        assert_eq!((blue.red(), blue.green(), blue.blue()), (0x5E, 0x5C, 0xE6));
        let png = png(PAGE).unwrap();
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    }

    #[test]
    fn a_pdf_has_a_page_per_month() {
        let pdf = pdf(&[PAGE.to_string(), PAGE.to_string()]).unwrap();
        let text = String::from_utf8_lossy(&pdf);
        assert!(text.starts_with("%PDF-1.4"));
        assert!(text.contains("/Count 2"));
        assert_eq!(text.matches("/Type /Page ").count(), 2);
        assert!(text.contains("/MediaBox [0 0 841.89 595.28]"), "A4 landscape in points");
        assert!(text.trim_end().ends_with("%%EOF"));
        // The cross-reference table points at each object.
        let xref: usize = text.rsplit("startxref\n").next().unwrap().lines().next().unwrap().parse().unwrap();
        assert!(pdf[xref..].starts_with(b"xref"));
        for line in text[xref..].lines().skip(3).take_while(|l| l.ends_with(" n ")) {
            let offset: usize = line[..10].parse().unwrap();
            assert!(
                pdf[offset..].starts_with(b"1 0 obj")
                    || String::from_utf8_lossy(&pdf[offset..offset + 12]).contains(" 0 obj")
            );
        }
    }
}
