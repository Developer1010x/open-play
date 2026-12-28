//! RAOP volume: `SET_PARAMETER` with a `text/parameters` body.
//!
//! [nto] 5.3: "The volume is a float value representing the audio attenuation
//! in dB. A value of –144 means the audio is muted. Then it goes from –30 to
//! 0." Example body: `volume: -11.123877`. [libraop] has the same range
//! (`VOLUME_MIN -30`, `VOLUME_MAX 0`).
//!
//! We map a 0-100 percentage linearly onto -30..0 dB, as [owntone]
//! `raop_volume_from_pct` does, with one difference: [owntone] sends -30 dB for
//! 0 % and keeps -144 for out-of-range input, so its 0 % is quiet but not
//! silent. We send -144 (muted) for 0 %, so that zero means no sound, which is
//! what [nto] gives -144 for.
//!
//! [nto]: super
//! [libraop]: super
//! [owntone]: super

/// Muted. [nto] 5.3.
///
/// [nto]: super
pub const MUTED_DB: f32 = -144.0;
/// Quietest audible level. [nto] 5.3.
///
/// [nto]: super
pub const MIN_DB: f32 = -30.0;
/// Full volume. [nto] 5.3.
///
/// [nto]: super
pub const MAX_DB: f32 = 0.0;

/// Percentage (0-100, clamped) to the receiver's dB value. 0 or less, and NaN,
/// mean muted.
pub fn percent_to_db(percent: f32) -> f32 {
    if percent.is_nan() || percent <= 0.0 {
        return MUTED_DB;
    }
    MIN_DB + (MAX_DB - MIN_DB) * percent.min(100.0) / 100.0
}

/// The `SET_PARAMETER` body for this percentage, six decimals as in [nto]'s
/// example and [owntone]'s `"volume: -%d.%06d\r\n"`.
///
/// [nto]: super
/// [owntone]: super
pub fn set_parameter_body(percent: f32) -> String {
    format!("volume: {:.6}\r\n", percent_to_db(percent))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mapping() {
        assert_eq!(percent_to_db(0.0), -144.0);
        assert_eq!(percent_to_db(-5.0), -144.0);
        assert_eq!(percent_to_db(f32::NAN), -144.0);
        assert_eq!(percent_to_db(100.0), 0.0);
        assert_eq!(percent_to_db(250.0), 0.0);
        assert_eq!(percent_to_db(50.0), -15.0);
        assert!((percent_to_db(1.0) - -29.7).abs() < 1e-5);
    }

    #[test]
    fn body_format() {
        assert_eq!(set_parameter_body(50.0), "volume: -15.000000\r\n");
        assert_eq!(set_parameter_body(0.0), "volume: -144.000000\r\n");
        assert_eq!(set_parameter_body(100.0), "volume: 0.000000\r\n");
    }
}
