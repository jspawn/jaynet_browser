//! Adapted for JayNet Browser from H5i v0.5.7 (Apache-2.0). See NOTICE.
const MAX_STRING: usize = 256 * 1024;

pub fn scrub_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len().min(MAX_STRING));
    let mut budget = MAX_STRING;
    let mut dropped = 0usize;
    for ch in text.chars() {
        let keep = match ch {
            '\t' | '\n' => Some(ch),
            // Carriage return is line-overwrite. Newline carries the meaning.
            '\r' => None,
            // C0, DEL, and the C1 block, which some terminals decode as escapes
            // in their own right.
            c if (c as u32) < 0x20 || (c as u32) == 0x7f => None,
            c if ((c as u32) >= 0x80 && (c as u32) <= 0x9f) => None,
            // Not controls, and they reorder the text around them, so a page
            // can render a URL as a host it is not.
            c if is_bidi_control(c) => None,
            c => Some(c),
        };
        let Some(ch) = keep else {
            dropped += 1;
            continue;
        };
        let len = ch.len_utf8();
        if len > budget {
            let rest = text.len().saturating_sub(out.len());
            out.push_str(&format!("…[{rest} more bytes not relayed]"));
            return out;
        }
        budget -= len;
        out.push(ch);
    }
    if dropped > 0 {
        out.push_str(&format!(" [{dropped} control characters removed]"));
    }
    out
}
pub fn is_bidi_control(c: char) -> bool {
    matches!(c,
        '\u{200E}' | '\u{200F}'          // LRM, RLM
        | '\u{202A}'..='\u{202E}'        // LRE, RLE, PDF, LRO, RLO
        | '\u{2066}'..='\u{2069}'        // LRI, RLI, FSI, PDI
    )
}
pub struct Secrets(Vec<(String, String)>);
impl Secrets {
    pub fn from_env() -> Self {
        Self::from_pairs(
            std::env::vars_os().filter_map(|(key, value)| {
                Some((key.into_string().ok()?, value.into_string().ok()?))
            }),
        )
    }
    fn from_pairs(pairs: impl Iterator<Item = (String, String)>) -> Self {
        let mut pairs: Vec<_> = pairs
            .filter(|(key, value)| {
                (key.starts_with("H5I_SECRET_") || key.starts_with("JAYNET_BROWSER_SECRET_"))
                    && value.len() >= 4
            })
            .collect();
        pairs.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then_with(|| a.0.cmp(&b.0)));
        Self(pairs)
    }
    pub fn redact(&self, text: &str) -> String {
        let mut out = text.to_owned();
        for (name, value) in &self.0 {
            if out.contains(value) {
                out = out.replace(value, &format!("${name}"));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks_longest_secret_first() {
        let secrets = Secrets::from_pairs(
            [
                ("H5I_SECRET_SHORT".into(), "demo".into()),
                ("JAYNET_BROWSER_SECRET_LONG".into(), "demovalue".into()),
            ]
            .into_iter(),
        );
        assert_eq!(
            secrets.redact("demovalue demo"),
            "$JAYNET_BROWSER_SECRET_LONG $H5I_SECRET_SHORT"
        );
    }

    #[test]
    fn scrubs_controls_and_truncates_at_character_boundaries() {
        assert_eq!(
            scrub_text("a\u{202e}\x1b\nb"),
            "a\nb [2 control characters removed]"
        );
        let long = "x".repeat(MAX_STRING - 1) + "é";
        assert!(scrub_text(&long).ends_with("[2 more bytes not relayed]"));
    }
}
