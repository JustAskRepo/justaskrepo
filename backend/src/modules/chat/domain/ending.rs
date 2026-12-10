/// Why an answer that stopped for `finish_reason` should not be kept as
/// complete, worded for the user. `None` means it finished normally. A stream
/// that ends without any reason was cut off in transit.
pub(crate) fn cut_off(finish_reason: Option<&str>) -> Option<&'static str> {
    match finish_reason {
        Some("STOP") => None,
        None => Some("The answer was cut off before it finished. Ask again"),
        Some("MAX_TOKENS") => Some("The answer hit the length limit. Ask a narrower question"),
        Some("RECITATION") => Some(
            "The model stopped because the answer quoted too much existing text. Ask for a summary instead",
        ),
        Some("SAFETY" | "PROHIBITED_CONTENT" | "SPII" | "BLOCKLIST") => {
            Some("The model's safety filter stopped this answer")
        }
        Some(_) => Some("The model stopped before finishing. Ask again"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_normal_stop_is_complete() {
        assert_eq!(cut_off(Some("STOP")), None);
        assert!(cut_off(None).is_some());
        assert!(cut_off(Some("RECITATION")).is_some());
        assert!(cut_off(Some("SOMETHING_NEW")).is_some());
    }
}
