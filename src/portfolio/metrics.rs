//! The statistics a backtest is judged on: drawdown, time- and money-weighted
//! return, volatility, Sharpe, Sortino, Calmar.
//!
//! Every function here takes plain slices and returns plain numbers, so each
//! one can be checked on its own. None of them knows about rupees.

use super::model::Episode;

/// Mean of a slice, or 0 for an empty one.
fn mean(values: &[f64]) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    values.iter().sum::<f64>() / values.len() as f64
}

/// Population standard deviation — the whole run is the population, not a
/// sample from a larger one.
pub fn stddev(values: &[f64]) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    let m = mean(values);
    (values.iter().map(|v| (v - m) * (v - m)).sum::<f64>() / values.len() as f64).sqrt()
}

/// Annualised standard deviation of a monthly return series.
pub fn volatility(monthly_returns: &[f64]) -> f64 {
    stddev(monthly_returns) * 12.0_f64.sqrt()
}

/// The deviation below which a return series counts as flat.
///
/// Summing squares of monthly returns leaves rounding dust — a perfectly
/// constant series comes out at about `1e-17` rather than exactly zero — and
/// dividing by that dust turns a ratio into a meaningless `1e16`. Anything this
/// small is no volatility at all.
const FLAT: f64 = 1e-12;

/// Return above the risk-free rate, per unit of volatility, annualised.
///
/// `risk_free_monthly` is a monthly fraction. A flat series has no ratio, so it
/// returns 0 rather than an absurdity that would poison a JSON payload.
pub fn sharpe(monthly_returns: &[f64], risk_free_monthly: f64) -> f64 {
    let sd = stddev(monthly_returns);
    if sd <= FLAT {
        return 0.0;
    }
    (mean(monthly_returns) - risk_free_monthly) / sd * 12.0_f64.sqrt()
}

/// Return above the risk-free rate, per unit of *downside* deviation.
///
/// Only the months that fell short of the risk-free rate count towards the
/// denominator, so a portfolio is not penalised for rising sharply.
pub fn sortino(monthly_returns: &[f64], risk_free_monthly: f64) -> f64 {
    if monthly_returns.is_empty() {
        return 0.0;
    }
    let downside: f64 = monthly_returns
        .iter()
        .map(|r| {
            let shortfall = (r - risk_free_monthly).min(0.0);
            shortfall * shortfall
        })
        .sum::<f64>()
        / monthly_returns.len() as f64;
    let deviation = downside.sqrt();
    if deviation <= FLAT {
        return 0.0;
    }
    (mean(monthly_returns) - risk_free_monthly) / deviation * 12.0_f64.sqrt()
}

/// The drawdown of an index at every point: `0` at a new high, `-0.3` thirty
/// percent below the running peak.
///
/// The peak starts at the index's own first value, so the series opens at 0
/// however the index is scaled.
pub fn drawdowns(index: &[f64]) -> Vec<f64> {
    let mut peak = index.first().copied().unwrap_or(1.0).max(f64::MIN_POSITIVE);
    index
        .iter()
        .map(|&x| {
            if x > peak {
                peak = x;
            }
            x / peak - 1.0
        })
        .collect()
}

/// The deepest point of a drawdown series, or 0 if it never fell.
pub fn max_drawdown(drawdown: &[f64]) -> f64 {
    drawdown.iter().copied().fold(0.0, f64::min)
}

/// The three deepest drawdown episodes, deepest first.
///
/// An episode runs from the last month at a high, through its trough, to the
/// month the portfolio got back to that high — or to nothing, if it had not by
/// the end of the run.
pub fn episodes(drawdown: &[f64]) -> Vec<Episode> {
    let n = drawdown.len();
    let mut out: Vec<Episode> = Vec::new();
    let mut peak = 0usize;

    for m in 1..=n {
        // A month at or above the old peak closes whatever episode was open.
        if m < n && drawdown[m] < 0.0 {
            continue;
        }
        if m - 1 > peak {
            let mut trough = peak + 1;
            for k in peak + 1..m {
                if drawdown[k] < drawdown[trough] {
                    trough = k;
                }
            }
            let recovered = if m < n { Some(m as u32) } else { None };
            out.push(Episode {
                peak: peak as u32,
                trough: trough as u32,
                recovered,
                depth: drawdown[trough],
                months_to_trough: (trough - peak) as u32,
                months_to_recover: recovered.map(|r| r - trough as u32),
            });
        }
        peak = m;
    }

    out.sort_by(|a, b| a.depth.total_cmp(&b.depth));
    out.truncate(3);
    out
}

/// The annual rate that makes a series of monthly contributions grow into
/// `final_value` — the money-weighted return.
///
/// Solved by Newton's method on the monthly rate, in the same future-value form
/// the UI's mock uses, then compounded to a year. Returns 0 when nothing went
/// in, since there is no rate to find.
pub fn xirr(contributions: &[f64], final_value: f64) -> f64 {
    let n = contributions.len();
    if n == 0 || contributions.iter().all(|c| *c == 0.0) || final_value <= 0.0 {
        return 0.0;
    }

    let mut rate = 0.01_f64;
    for _ in 0..100 {
        let mut f = -final_value;
        let mut d = 0.0;
        for (m, &c) in contributions.iter().enumerate() {
            if c == 0.0 {
                continue;
            }
            // Months this contribution compounds for, counting the month it
            // arrives in: the first one earns the full run's return.
            let periods = (n - m) as f64;
            f += c * (1.0 + rate).powf(periods);
            d += periods * c * (1.0 + rate).powf(periods - 1.0);
        }
        if d.abs() < 1e-12 {
            break;
        }
        let next = rate - f / d;
        // A step that leaves the domain means the iteration has lost the root.
        if !next.is_finite() || next <= -1.0 {
            break;
        }
        let converged = (next - rate).abs() < 1e-12;
        rate = next;
        if converged {
            break;
        }
    }

    if rate.is_finite() {
        (1.0 + rate).powi(12) - 1.0
    } else {
        0.0
    }
}

/// Take inflation out of a nominal rate: a 12% return against 6% inflation is
/// a 5.66% real return, not 6%.
pub fn real_rate(nominal: f64, inflation: f64) -> f64 {
    (1.0 + nominal) / (1.0 + inflation) - 1.0
}

/// Time-weighted return divided by the depth of the worst drawdown. Zero when
/// the portfolio never fell, since there is nothing to divide by.
pub fn calmar(twr: f64, mdd: f64) -> f64 {
    if mdd.abs() <= FLAT {
        return 0.0;
    }
    twr / mdd.abs()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_flat_series_never_draws_down() {
        let index = vec![1.0; 10];
        let dd = drawdowns(&index);
        assert!(dd.iter().all(|x| *x == 0.0));
        assert_eq!(max_drawdown(&dd), 0.0);
        assert!(episodes(&dd).is_empty());
    }

    #[test]
    fn drawdown_measures_from_the_running_peak() {
        //            0    1    2    3    4    5
        let index = [1.0, 1.2, 0.9, 0.6, 1.2, 1.5];
        let dd = drawdowns(&index);
        assert_eq!(dd[0], 0.0);
        assert_eq!(dd[1], 0.0, "a new high is not a drawdown");
        assert!(
            (dd[3] - (0.6 / 1.2 - 1.0)).abs() < 1e-12,
            "half off the peak"
        );
        assert_eq!(dd[4], 0.0, "back to the peak exactly");
        assert!((max_drawdown(&dd) - (-0.5)).abs() < 1e-12);
    }

    #[test]
    fn episodes_report_peak_trough_and_recovery() {
        let index = [1.0, 1.2, 0.9, 0.6, 1.2, 1.5, 1.4];
        let dd = drawdowns(&index);
        let episodes = episodes(&dd);

        assert_eq!(episodes.len(), 2);
        let worst = &episodes[0];
        assert_eq!(worst.peak, 1, "the fall started from the month 1 high");
        assert_eq!(worst.trough, 3);
        assert_eq!(worst.recovered, Some(4));
        assert_eq!(worst.months_to_trough, 2);
        assert_eq!(worst.months_to_recover, Some(1));
        assert!((worst.depth - (-0.5)).abs() < 1e-12);

        // The run ends below its peak, so the last episode never recovered.
        assert_eq!(episodes[1].recovered, None);
        assert_eq!(episodes[1].months_to_recover, None);
    }

    #[test]
    fn episodes_keep_only_the_three_deepest() {
        // Six separate dips of increasing depth, each recovering fully.
        let mut index = vec![1.0];
        for depth in 1..=6 {
            index.push(1.0 - depth as f64 / 100.0);
            index.push(1.0);
        }
        let found = episodes(&drawdowns(&index));
        assert_eq!(found.len(), 3);
        assert!(found[0].depth < found[1].depth, "deepest first");
        assert!((found[0].depth - (-0.06)).abs() < 1e-12);
    }

    #[test]
    fn xirr_recovers_a_known_rate() {
        // ₹10,000 a month for five years at exactly 1% a month.
        let monthly = 0.01_f64;
        let contributions = vec![10_000.0; 60];
        let mut value = 0.0;
        for c in &contributions {
            value = (value + c) * (1.0 + monthly);
        }
        let found = xirr(&contributions, value);
        let expected = (1.0 + monthly).powi(12) - 1.0;
        assert!(
            (found - expected).abs() < 1e-9,
            "expected {expected}, got {found}"
        );
    }

    #[test]
    fn xirr_of_nothing_is_zero() {
        assert_eq!(xirr(&[], 100.0), 0.0);
        assert_eq!(xirr(&[0.0, 0.0], 100.0), 0.0);
        assert_eq!(xirr(&[100.0], 0.0), 0.0, "a wipeout has no rate to find");
    }

    #[test]
    fn volatility_and_sharpe_behave() {
        let steady = vec![0.01; 24];
        assert!(
            volatility(&steady) < 1e-15,
            "a constant series barely wobbles"
        );
        assert_eq!(sharpe(&steady, 0.0), 0.0, "no volatility, no ratio");

        let bumpy: Vec<f64> = (0..24)
            .map(|m| if m % 2 == 0 { 0.03 } else { -0.01 })
            .collect();
        assert!(volatility(&bumpy) > 0.0);
        assert!(
            sharpe(&bumpy, 0.0) > 0.0,
            "a positive mean earns a positive ratio"
        );
        assert!(
            sharpe(&bumpy, 0.02) < 0.0,
            "a risk-free rate above the mean turns it negative"
        );
    }

    #[test]
    fn sortino_ignores_the_upside() {
        // Same mean, but one series falls further on its down months.
        let gentle: Vec<f64> = (0..12)
            .map(|m| if m % 2 == 0 { 0.03 } else { -0.01 })
            .collect();
        let harsh: Vec<f64> = (0..12)
            .map(|m| if m % 2 == 0 { 0.07 } else { -0.05 })
            .collect();
        assert!((mean(&gentle) - mean(&harsh)).abs() < 1e-12);
        assert!(
            sortino(&harsh, 0.0) < sortino(&gentle, 0.0),
            "deeper down months cost more"
        );

        let only_up = vec![0.01; 12];
        assert_eq!(sortino(&only_up, 0.0), 0.0, "no downside, no ratio");
    }

    #[test]
    fn real_rates_take_inflation_out() {
        assert!((real_rate(0.06, 0.06)).abs() < 1e-12);
        let real = real_rate(0.12, 0.06);
        assert!(real < 0.06, "not simply 12 minus 6");
        assert!((real - (1.12 / 1.06 - 1.0)).abs() < 1e-12);
    }

    #[test]
    fn calmar_needs_a_drawdown() {
        assert_eq!(calmar(0.12, 0.0), 0.0);
        assert!((calmar(0.12, -0.4) - 0.3).abs() < 1e-12);
    }
}
