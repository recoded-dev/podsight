//! Amounts of CPU and memory in words.

const KIB: f64 = 1024.;
const MIB: f64 = KIB * 1024.;
const GIB: f64 = MIB * 1024.;

/// For a table, where the points should be below each other.
pub fn cores(count: f64) -> String {
    format!("{count:.3}")
}

/// For a sentence: `0.25`.
pub fn short_cores(count: f64) -> String {
    let text = cores(count);
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

pub fn memory(bytes: f64) -> String {
    // What rounds to 1024 MiB is 1 GiB.
    if bytes >= GIB - MIB / 2. {
        format!("{:.1} GiB", bytes / GIB)
    } else if bytes >= MIB {
        format!("{:.0} MiB", bytes / MIB)
    } else {
        format!("{:.0} KiB", bytes / KIB)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn amounts_are_short() {
        assert_eq!(cores(0.25), "0.250");
        assert_eq!(cores(0.), "0.000");
        assert_eq!(short_cores(0.25), "0.25");
        assert_eq!(short_cores(0.), "0");
        assert_eq!(short_cores(10.), "10");
        assert_eq!(memory(0.), "0 KiB");
        assert_eq!(memory(64. * MIB), "64 MiB");
        assert_eq!(memory(1023.9 * MIB), "1.0 GiB");
        assert_eq!(memory(1.5 * GIB), "1.5 GiB");
    }
}
