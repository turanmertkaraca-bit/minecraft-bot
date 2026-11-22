//! Tick and time constants.
//!
//! Human timings are always expressed in **milliseconds** and converted here.
//! Sampling human reaction times in ticks would silently make the agent
//! superhuman when the test harness runs the server faster than 20 TPS.

/// Milliseconds per game tick at the vanilla 20 TPS.
pub const TICK_MS: u64 = 50;

/// Ticks per second at vanilla speed.
pub const TPS: u32 = 20;

/// Convert wall-clock milliseconds to ticks at a given server tick rate.
pub fn ms_to_ticks(ms: f64, tick_rate: u32) -> f64 {
    ms * (tick_rate as f64) / 1000.0
}

pub fn ticks_to_ms(ticks: f64, tick_rate: u32) -> f64 {
    ticks * 1000.0 / (tick_rate as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_tick_at_vanilla_is_50ms() {
        assert_eq!(ms_to_ticks(50.0, 20), 1.0);
        assert_eq!(ticks_to_ms(1.0, 20), 50.0);
    }

    #[test]
    fn human_delay_is_preserved_in_ms_across_speeds() {
        // 250ms = 5 ticks at 20 TPS, 20 ticks at 80 TPS, still 250ms.
        assert_eq!(ms_to_ticks(250.0, 20), 5.0);
        assert_eq!(ms_to_ticks(250.0, 80), 20.0);
        assert!((ticks_to_ms(ms_to_ticks(250.0, 80), 80) - 250.0).abs() < 1e-9);
    }
}
