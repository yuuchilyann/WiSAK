//! Bands, channel numbers and the frequency range a BSS occupies.

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Band {
    Ghz2,
    Ghz5,
    Ghz6,
}

impl Band {
    pub fn of(mhz: u32) -> Option<Band> {
        match mhz {
            2401..=2495 => Some(Band::Ghz2),
            5150..=5924 => Some(Band::Ghz5),
            5925..=7125 => Some(Band::Ghz6),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Band::Ghz2 => "2.4",
            Band::Ghz5 => "5",
            Band::Ghz6 => "6",
        }
    }

    /// Channel number of a center frequency.
    pub fn channel(self, mhz: u32) -> Option<u8> {
        let offset = |base: u32| {
            let d = mhz.checked_sub(base)?;
            (d > 0 && d.is_multiple_of(5)).then(|| u8::try_from(d / 5).ok())?
        };
        match self {
            Band::Ghz2 if mhz == 2484 => Some(14),
            Band::Ghz2 => offset(2407).filter(|c| *c <= 13),
            Band::Ghz5 => offset(5000),
            // Operating class 136 is the one exception to the 5950 MHz grid.
            Band::Ghz6 if mhz == 5935 => Some(2),
            Band::Ghz6 => offset(5950),
        }
    }

    /// Center frequency of a channel number (also of wide-channel centers).
    pub fn mhz(self, channel: u8) -> u32 {
        let c = u32::from(channel);
        match self {
            Band::Ghz2 if channel == 14 => 2484,
            Band::Ghz2 => 2407 + 5 * c,
            Band::Ghz5 => 5000 + 5 * c,
            Band::Ghz6 if channel == 2 => 5935,
            Band::Ghz6 => 5950 + 5 * c,
        }
    }
}

/// The spectrum a BSS uses, in MHz.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub center: u32,
    pub width: u32,
    /// Center of the second, separate 80 MHz block of an 80+80 MHz BSS.
    pub second: Option<u32>,
}

impl Span {
    pub fn new(center: u32, width: u32) -> Span {
        Span { center, width, second: None }
    }

    /// The block of `width` MHz that a primary channel belongs to, for systems
    /// that tell only channel and width. `None` where the standard allows more
    /// than one: 40 MHz in the 2.4 GHz band and 320 MHz.
    pub fn block(band: Band, primary: u32, width: u32) -> Option<Span> {
        let first = match (band, primary) {
            _ if width == 20 => primary,
            (Band::Ghz2, _) => return None,
            (Band::Ghz5, ..5500) => 5180,
            (Band::Ghz5, ..5745) => 5500,
            (Band::Ghz5, _) => 5745,
            (Band::Ghz6, _) => 5955,
        };
        if !matches!(width, 20 | 40 | 80 | 160) {
            return None;
        }
        let low = first - 10 + primary.checked_sub(first)? / width * width;
        Some(Span::new(low + width / 2, width))
    }

    pub fn low(self) -> u32 {
        self.center.saturating_sub(self.width / 2)
    }

    pub fn high(self) -> u32 {
        self.center + self.width / 2
    }

    /// Contiguous blocks as (low, high): two for 80+80 MHz, otherwise one.
    pub fn blocks(self) -> impl Iterator<Item = (u32, u32)> {
        std::iter::once(self.center)
            .chain(self.second)
            .map(move |c| (c.saturating_sub(self.width / 2), c + self.width / 2))
    }

    /// Whether both use some of the same frequencies.
    pub fn overlaps(self, other: Span) -> bool {
        self.blocks().any(|(a, b)| other.blocks().any(|(c, d)| a < d && c < b))
    }

    /// Whether the 20 MHz primary channel lies inside the (first) block.
    pub fn holds(self, primary: u32) -> bool {
        self.low() + 10 <= primary && primary + 10 <= self.high()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlap() {
        // Channels 1 and 4 share spectrum, 1 and 6 do not, nor do neighbours that only touch.
        assert!(Span::new(2412, 20).overlaps(Span::new(2427, 20)));
        assert!(!Span::new(2412, 20).overlaps(Span::new(2437, 20)));
        assert!(!Span::new(5180, 20).overlaps(Span::new(5200, 20)));
        let split = Span { center: 5210, width: 80, second: Some(5775) };
        assert!(split.overlaps(Span::new(5745, 20)));
        assert!(!split.overlaps(Span::new(5500, 20)));
    }

    #[test]
    fn channel_and_frequency_round_trip() {
        for (band, ch, mhz) in [
            (Band::Ghz2, 1, 2412),
            (Band::Ghz2, 13, 2472),
            (Band::Ghz2, 14, 2484),
            (Band::Ghz5, 36, 5180),
            (Band::Ghz5, 165, 5825),
            (Band::Ghz6, 1, 5955),
            (Band::Ghz6, 2, 5935),
            (Band::Ghz6, 93, 6415),
            (Band::Ghz6, 233, 7115),
        ] {
            assert_eq!(band.channel(mhz), Some(ch));
            assert_eq!(band.mhz(ch), mhz);
            assert_eq!(Band::of(mhz), Some(band));
        }
        assert_eq!(Band::Ghz5.channel(5181), None);
        assert_eq!(Band::of(900), None);
    }

    #[test]
    fn blocks_from_channel_and_width() {
        let block = |band: Band, ch, width| {
            Span::block(band, band.mhz(ch), width).map(|s| (s.low(), s.high()))
        };
        assert_eq!(block(Band::Ghz2, 6, 20), Some((2427, 2447)));
        assert_eq!(block(Band::Ghz2, 6, 40), None);
        assert_eq!(block(Band::Ghz5, 40, 40), Some((5170, 5210)));
        assert_eq!(block(Band::Ghz5, 48, 80), Some((5170, 5250)));
        assert_eq!(block(Band::Ghz5, 64, 160), Some((5170, 5330)));
        assert_eq!(block(Band::Ghz5, 116, 80), Some((5570, 5650)));
        assert_eq!(block(Band::Ghz5, 161, 80), Some((5735, 5815)));
        assert_eq!(block(Band::Ghz6, 37, 80), Some((6105, 6185)));
        assert_eq!(block(Band::Ghz6, 37, 320), None);
    }
}
