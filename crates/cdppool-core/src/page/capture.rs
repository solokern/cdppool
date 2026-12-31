//! Pictures of a page.

#![forbid(unsafe_code)]

use super::{MAX_PIXELS, Page};
use crate::{Error, Result, base64, json::Json};

pub(crate) struct Picture {
    pub(crate) png: Vec<u8>,
    /// In device pixels.
    pub(crate) width: u32,
    pub(crate) height: u32,
    /// The page is larger than the picture.
    pub(crate) is_truncated: bool,
}

impl Page<'_> {
    /// Takes a picture of the window, or of the whole page up to a height in device pixels.
    pub(crate) fn capture(&mut self, max_height: Option<u32>) -> Result<Picture> {
        let mut params = Json::object([
            ("format", "png".into()),
            // Compresses less, but in a tenth of the time.
            ("optimizeForSpeed", true.into()),
            ("captureBeyondViewport", max_height.is_some().into()),
        ]);
        let mut is_truncated = false;
        if let Some(max_height) = max_height {
            let page = self.call("Page.getLayoutMetrics", Json::object([]))?;
            let mut edge = |key, window: u32, limit: u32| {
                let content = page.number(key).unwrap_or_default().ceil();
                let limit = (f64::from(limit) / self.view.scale).floor();
                is_truncated |= content > limit;
                Json::from(content.max(window.into()).min(limit))
            };
            let clip = Json::object([
                ("x", 0u32.into()),
                ("y", 0u32.into()),
                (
                    "width",
                    edge("cssContentSize.width", self.view.width, MAX_PIXELS),
                ),
                (
                    "height",
                    edge("cssContentSize.height", self.view.height, max_height),
                ),
                ("scale", 1u32.into()),
            ]);
            params.set("clip", clip);
        }
        let reply = self.call("Page.captureScreenshot", params)?;
        let png = reply.text("data").and_then(base64::decode);
        let png = png.ok_or_else(|| Error::browser("the browser sent no picture"))?;
        let size = size(&png);
        let (width, height) = size.ok_or_else(|| Error::browser("the picture is no PNG"))?;
        Ok(Picture {
            png,
            width,
            height,
            is_truncated,
        })
    }
}

/// Width and height from the header of a PNG.
fn size(png: &[u8]) -> Option<(u32, u32)> {
    let header = png.strip_prefix(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR")?;
    let (width, rest) = header.split_first_chunk()?;
    let (height, _) = rest.split_first_chunk()?;
    Some((u32::from_be_bytes(*width), u32::from_be_bytes(*height)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_header_has_the_size() {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\x0a\0\0\0\x06".to_vec();
        assert_eq!(size(&png), None);
        png.extend([64, 8, 6]);
        assert_eq!(size(&png), Some((2560, 1600)));
        assert_eq!(size(b"GIF89a"), None);
    }
}
