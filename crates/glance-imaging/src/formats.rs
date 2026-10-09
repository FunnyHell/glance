use std::path::Path;

/// File kinds the application can show.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum FileKind {
    Jpeg,
    Png,
    Gif,
    WebP,
    Bmp,
    Tiff,
    Ico,
}

impl FileKind {
    pub const ALL: [FileKind; 7] = [
        FileKind::Jpeg,
        FileKind::Png,
        FileKind::Gif,
        FileKind::WebP,
        FileKind::Bmp,
        FileKind::Tiff,
        FileKind::Ico,
    ];

    pub fn label(self) -> &'static str {
        match self {
            FileKind::Jpeg => "JPEG",
            FileKind::Png => "PNG",
            FileKind::Gif => "GIF",
            FileKind::WebP => "WebP",
            FileKind::Bmp => "BMP",
            FileKind::Tiff => "TIFF",
            FileKind::Ico => "ICO",
        }
    }

    pub fn image_format(self) -> image::ImageFormat {
        match self {
            FileKind::Jpeg => image::ImageFormat::Jpeg,
            FileKind::Png => image::ImageFormat::Png,
            FileKind::Gif => image::ImageFormat::Gif,
            FileKind::WebP => image::ImageFormat::WebP,
            FileKind::Bmp => image::ImageFormat::Bmp,
            FileKind::Tiff => image::ImageFormat::Tiff,
            FileKind::Ico => image::ImageFormat::Ico,
        }
    }

    /// Kinds that may contain several frames.
    pub fn may_be_animated(self) -> bool {
        matches!(self, FileKind::Gif | FileKind::WebP | FileKind::Png)
    }

    pub fn mime(self) -> &'static str {
        match self {
            FileKind::Jpeg => "image/jpeg",
            FileKind::Png => "image/png",
            FileKind::Gif => "image/gif",
            FileKind::WebP => "image/webp",
            FileKind::Bmp => "image/bmp",
            FileKind::Tiff => "image/tiff",
            FileKind::Ico => "image/vnd.microsoft.icon",
        }
    }

    pub fn extensions(self) -> &'static [&'static str] {
        match self {
            FileKind::Jpeg => &["jpg", "jpeg", "jpe", "jfif"],
            FileKind::Png => &["png", "apng"],
            FileKind::Gif => &["gif"],
            FileKind::WebP => &["webp"],
            FileKind::Bmp => &["bmp", "dib"],
            FileKind::Tiff => &["tif", "tiff"],
            FileKind::Ico => &["ico"],
        }
    }
}

/// Detects the kind by extension (case-insensitive). No file access.
pub fn kind_from_path(path: &Path) -> Option<FileKind> {
    let ext = path.extension()?.to_str()?;
    kind_from_ext(ext)
}

pub fn kind_from_ext(ext: &str) -> Option<FileKind> {
    let ext = ext.to_ascii_lowercase();
    FileKind::ALL
        .into_iter()
        .find(|k| k.extensions().contains(&ext.as_str()))
}

pub fn is_supported(path: &Path) -> bool {
    kind_from_path(path).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_by_extension() {
        assert_eq!(kind_from_path(Path::new("a/B.JPG")), Some(FileKind::Jpeg));
        assert_eq!(kind_from_path(Path::new("x.webp")), Some(FileKind::WebP));
        assert_eq!(kind_from_path(Path::new("x.Tiff")), Some(FileKind::Tiff));
        assert_eq!(kind_from_path(Path::new("x.txt")), None);
        assert_eq!(kind_from_path(Path::new("noext")), None);
    }
}
