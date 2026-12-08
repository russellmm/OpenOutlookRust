use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::atomic::{AtomicI64, Ordering};

use url::Url;

pub const MAXIMUM_IMAGE_BYTES: usize = 8 * 1024 * 1024;
pub const MAXIMUM_IMAGE_PIXELS: u64 = 16 * 1024 * 1024;
pub const MAXIMUM_IMAGE_DIMENSION: u32 = 8192;
pub const MAXIMUM_MESSAGE_PIXELS: i64 = 64 * 1024 * 1024;
pub const PREVIEW_DECODE_WIDTH: u32 = 1600;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageInfo {
    pub width: u32,
    pub height: u32,
    pub mime_type: &'static str,
}

impl ImageInfo {
    /// Scaled preview pixel count (matching SafeInlineImage.PreviewSize in OpenOutlook).
    pub fn preview_pixels(self) -> i64 {
        let (w, h) = if self.width <= PREVIEW_DECODE_WIDTH {
            (self.width, self.height)
        } else {
            let scaled_h = ((self.height as f64) * (PREVIEW_DECODE_WIDTH as f64)
                / (self.width as f64))
                .round()
                .max(1.0) as u32;
            (PREVIEW_DECODE_WIDTH, scaled_h)
        };
        (w as i64) * (h as i64)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ImageError {
    #[error("image is empty or exceeds the {MAXIMUM_IMAGE_BYTES}-byte limit")]
    SizeLimit,
    #[error("unsupported or corrupt image format")]
    UnsupportedFormat,
    #[error("image dimensions ({width}x{height}) exceed safety limits")]
    DimensionsLimit { width: u32, height: u32 },
}

/// Validates PNG, GIF, JPEG, and WebP headers and enforces OpenOutlook's byte and pixel caps.
pub fn validate_image(bytes: &[u8]) -> Result<ImageInfo, ImageError> {
    if bytes.is_empty() || bytes.len() > MAXIMUM_IMAGE_BYTES {
        return Err(ImageError::SizeLimit);
    }

    let (width, height, mime_type) = if bytes.len() >= 24
        && bytes[..8] == [137, 80, 78, 71, 13, 10, 26, 10]
        && &bytes[12..16] == b"IHDR"
    {
        let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
        let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
        (w, h, "image/png")
    } else if bytes.len() >= 10 && (&bytes[..6] == b"GIF87a" || &bytes[..6] == b"GIF89a") {
        let w = u16::from_le_bytes([bytes[6], bytes[7]]) as u32;
        let h = u16::from_le_bytes([bytes[8], bytes[9]]) as u32;
        (w, h, "image/gif")
    } else if bytes.len() >= 4 && bytes[0] == 0xFF && bytes[1] == 0xD8 {
        let (w, h) = read_jpeg_size(bytes)?;
        (w, h, "image/jpeg")
    } else if is_webp(bytes) {
        let (w, h) = read_webp_size(bytes)?;
        (w, h, "image/webp")
    } else {
        return Err(ImageError::UnsupportedFormat);
    };

    if width == 0
        || height == 0
        || width > MAXIMUM_IMAGE_DIMENSION
        || height > MAXIMUM_IMAGE_DIMENSION
        || (width as u64) * (height as u64) > MAXIMUM_IMAGE_PIXELS
    {
        return Err(ImageError::DimensionsLimit { width, height });
    }

    Ok(ImageInfo {
        width,
        height,
        mime_type,
    })
}

fn is_webp(bytes: &[u8]) -> bool {
    bytes.len() >= 30 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP"
}

fn read_webp_size(bytes: &[u8]) -> Result<(u32, u32), ImageError> {
    let chunk = &bytes[12..16];
    if chunk == b"VP8X" {
        let w = 1 + (bytes[24] as u32 | ((bytes[25] as u32) << 8) | ((bytes[26] as u32) << 16));
        let h = 1 + (bytes[27] as u32 | ((bytes[28] as u32) << 8) | ((bytes[29] as u32) << 16));
        return Ok((w, h));
    }
    if chunk == b"VP8L" && bytes[20] == 0x2F {
        let bits = u32::from_le_bytes([bytes[21], bytes[22], bytes[23], bytes[24]]);
        let w = (bits & 0x3FFF) + 1;
        let h = ((bits >> 14) & 0x3FFF) + 1;
        return Ok((w, h));
    }
    if chunk == b"VP8 " && bytes[23] == 0x9D && bytes[24] == 0x01 && bytes[25] == 0x2A {
        let w = (u16::from_le_bytes([bytes[26], bytes[27]]) & 0x3FFF) as u32;
        let h = (u16::from_le_bytes([bytes[28], bytes[29]]) & 0x3FFF) as u32;
        return Ok((w, h));
    }
    Err(ImageError::UnsupportedFormat)
}

fn read_jpeg_size(bytes: &[u8]) -> Result<(u32, u32), ImageError> {
    let mut offset = 2usize;
    while offset + 4 < bytes.len() {
        if bytes[offset] != 0xFF {
            break;
        }
        offset += 1;
        while offset < bytes.len() && bytes[offset] == 0xFF {
            offset += 1;
        }
        if offset >= bytes.len() {
            break;
        }
        let marker = bytes[offset];
        offset += 1;
        if matches!(marker, 0xD8 | 0xD9 | 0x01 | 0xD0..=0xD7) {
            continue;
        }
        if marker == 0xDA || offset + 2 > bytes.len() {
            break;
        }
        let length = u16::from_be_bytes([bytes[offset], bytes[offset + 1]]) as usize;
        if length < 2 || offset + length > bytes.len() {
            break;
        }
        if matches!(
            marker,
            0xC0 | 0xC1
                | 0xC2
                | 0xC3
                | 0xC5
                | 0xC6
                | 0xC7
                | 0xC9
                | 0xCA
                | 0xCB
                | 0xCD
                | 0xCE
                | 0xCF
        ) {
            if length < 7 {
                break;
            }
            let h = u16::from_be_bytes([bytes[offset + 3], bytes[offset + 4]]) as u32;
            let w = u16::from_be_bytes([bytes[offset + 5], bytes[offset + 6]]) as u32;
            return Ok((w, h));
        }
        offset += length;
    }
    Err(ImageError::UnsupportedFormat)
}

/// Thread-safe aggregate pixel budget for a single message.
#[derive(Debug)]
pub struct DecodedPixelBudget {
    remaining: AtomicI64,
    used: AtomicI64,
}

impl DecodedPixelBudget {
    pub fn new(total_pixels: i64) -> Self {
        assert!(total_pixels > 0);
        Self {
            remaining: AtomicI64::new(total_pixels),
            used: AtomicI64::new(0),
        }
    }

    pub fn used(&self) -> i64 {
        self.used.load(Ordering::Relaxed)
    }

    pub fn try_reserve(&self, pixels: i64) -> bool {
        if pixels <= 0 {
            return false;
        }
        loop {
            let observed = self.remaining.load(Ordering::Acquire);
            if observed < pixels {
                return false;
            }
            if self
                .remaining
                .compare_exchange(observed, observed - pixels, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                self.used.fetch_add(pixels, Ordering::Relaxed);
                return true;
            }
        }
    }
}

/// Matches SafeRemoteImageLoader.TryAcceptUrl from OpenOutlook.
pub fn parse_safe_remote_image_url(value: &str) -> Option<Url> {
    if value.len() > 2048 || value.chars().any(|c| c.is_control()) {
        return None;
    }
    let trimmed = value.trim();
    let candidate = if trimmed.starts_with("//") {
        format!("https:{trimmed}")
    } else {
        trimmed.to_string()
    };
    let parsed = Url::parse(&candidate).ok()?;
    if !matches!(parsed.scheme(), "https" | "http") {
        return None;
    }
    if parsed.port().is_some() {
        // Only default ports (80 for http, 443 for https) are accepted; Url::port() returns None for default ports.
        return None;
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return None;
    }
    let host = match parsed.host()? {
        url::Host::Domain(d) => d,
        url::Host::Ipv4(_) | url::Host::Ipv6(_) => return None,
    };
    if host.is_empty() || host.len() > 253 {
        return None;
    }
    let lower = host.to_ascii_lowercase();
    if lower == "localhost"
        || lower.ends_with(".localhost")
        || lower.ends_with(".local")
        || lower.ends_with(".internal")
    {
        return None;
    }
    Some(parsed)
}

/// Matches SafeRemoteImageLoader.IsPublicAddress from OpenOutlook.
pub fn is_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_public_ipv4(v4),
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_public_ipv4(v4);
            }
            is_public_ipv6(v6)
        }
    }
}

fn is_public_ipv4(ip: Ipv4Addr) -> bool {
    let b = ip.octets();
    let is_private_or_special = matches!(b[0], 0 | 10 | 127 | 224..=255)
        || (b[0] == 169 && b[1] == 254)
        || (b[0] == 172 && (16..=31).contains(&b[1]))
        || (b[0] == 192 && matches!(b[1], 168 | 0 | 2))
        || (b[0] == 192 && b[1] == 88 && b[2] == 99)
        || (b[0] == 100 && (64..=127).contains(&b[1]))
        || (b[0] == 198 && (matches!(b[1], 18 | 19) || (b[1] == 51 && b[2] == 100)))
        || (b[0] == 203 && b[1] == 0 && b[2] == 113);
    !is_private_or_special
}

fn is_public_ipv6(ip: Ipv6Addr) -> bool {
    if ip.is_loopback() || ip.is_multicast() || ip.is_unspecified() {
        return false;
    }
    let segs = ip.segments();
    // Link-local fe80::/10, site-local fec0::/10, unique-local fc00::/7
    let first_byte = (segs[0] >> 8) as u8;
    if !(0x20..=0x3F).contains(&first_byte) {
        return false;
    }
    // Documentation 2001:db8::/32
    !(segs[0] == 0x2001 && segs[1] == 0x0db8)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG_1X1: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90,
        0x77, 0x53, 0xDE,
    ];

    #[test]
    fn validates_png_and_rejects_garbage() {
        let info = validate_image(PNG_1X1).expect("valid png header");
        assert_eq!(info.width, 1);
        assert_eq!(info.height, 1);
        assert_eq!(info.mime_type, "image/png");
        assert!(validate_image(b"not an image").is_err());
        assert!(validate_image(b"<svg xmlns='http://www.w3.org/2000/svg'></svg>").is_err());
        assert!(validate_image(b"BM\x36\x00\x00\x00\x00\x00\x00\x00").is_err());
        assert!(validate_image(&[]).is_err());
        assert!(matches!(
            validate_image(&vec![0u8; MAXIMUM_IMAGE_BYTES + 1]),
            Err(ImageError::SizeLimit)
        ));

        // Oversized dimensions (9000x100 PNG header)
        let mut huge_png = PNG_1X1.to_vec();
        huge_png[16..20].copy_from_slice(&9000u32.to_be_bytes());
        huge_png[20..24].copy_from_slice(&100u32.to_be_bytes());
        assert!(matches!(
            validate_image(&huge_png),
            Err(ImageError::DimensionsLimit { .. })
        ));
    }

    #[test]
    fn remote_url_and_ip_filters() {
        assert!(parse_safe_remote_image_url("https://cdn.example.com/logo.png").is_some());
        assert!(parse_safe_remote_image_url("http://localhost/evil.png").is_none());
        assert!(parse_safe_remote_image_url("https://127.0.0.1/evil.png").is_none());
        assert!(parse_safe_remote_image_url("https://example.com:8443/evil.png").is_none());
        assert!(parse_safe_remote_image_url("javascript:alert(1)").is_none());

        assert!(is_public_ip(IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34))));
        assert!(!is_public_ip(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 1))));
        assert!(!is_public_ip(IpAddr::V4(Ipv4Addr::new(192, 0, 0, 1))));
        assert!(!is_public_ip(IpAddr::V4(Ipv4Addr::new(198, 18, 0, 1))));
        assert!(!is_public_ip(IpAddr::V4(Ipv4Addr::new(192, 88, 99, 1))));
        assert!(!is_public_ip(IpAddr::V4(Ipv4Addr::new(0, 0, 0, 0))));
        assert!(!is_public_ip(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1))));
        assert!(!is_public_ip(IpAddr::V4(Ipv4Addr::new(169, 254, 169, 254))));

        // IPv6 public, mapped loopback, documentation, and ULA
        assert!(is_public_ip(IpAddr::V6("2606:2800:220:1::1".parse().unwrap())));
        assert!(!is_public_ip(IpAddr::V6("::ffff:127.0.0.1".parse().unwrap())));
        assert!(!is_public_ip(IpAddr::V6("2001:db8::1".parse().unwrap())));
        assert!(!is_public_ip(IpAddr::V6("fd00::1".parse().unwrap())));
        assert!(!is_public_ip(IpAddr::V6("fe80::1".parse().unwrap())));
    }
}
