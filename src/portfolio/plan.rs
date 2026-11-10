//! The investment plan: how much money arrives in each month.
//!
//! A port of the UI's `plan.js`, so that the figures the plan step shows and
//! the figures the engine runs on cannot drift apart. The salary and the
//! savings rate each travel from a start to an end along a [`Curve`], changing
//! once a year rather than every month, because that is how a raise and a new
//! savings habit actually arrive.

use crate::error::XfingineError;
use crate::num::to_rupees;

use super::model::{Curve, InvestmentPlan, PlanYear, SalaryBy};
use super::ym::Ym;

/// Where a value is on its way from `a` to `b`, a fraction `x` of the way
/// along, following `curve`.
///
/// `Compound` needs both ends positive to grow by a constant percentage; if
/// either end is zero it falls back to a straight line, because there is no
/// ratio to compound.
pub fn along(curve: Curve, a: f64, b: f64, x: f64) -> f64 {
    match curve {
        Curve::Compound => {
            if a > 0.0 && b > 0.0 {
                a * (b / a).powf(x)
            } else {
                a + (b - a) * x
            }
        }
        Curve::Linear => a + (b - a) * x,
        Curve::FastEarly => a + (b - a) * (1.0 - (1.0 - x) * (1.0 - x)),
        Curve::FastLate => a + (b - a) * (x * x),
        Curve::SCurve => a + (b - a) * (x * x * (3.0 - 2.0 * x)),
    }
}

/// A plan resolved against the calendar: its contribution months, its yearly
/// rows, and the money that arrives in any month of the run.
#[derive(Debug, Clone)]
pub struct ResolvedPlan {
    /// The plan's first contribution month.
    pub start: Ym,
    /// How many contribution months the plan covers.
    pub months: u32,
    /// One row per contribution year.
    pub rows: Vec<PlanYear>,
    /// Each contribution year's monthly investment, in full `f64` precision —
    /// [`PlanYear::monthly`] is the same number rounded to rupees.
    monthly: Vec<f64>,
    /// The lumpsum, which lands with the first instalment.
    lumpsum: f64,
}

impl ResolvedPlan {
    /// Work out the plan's yearly rows and contribution months.
    pub fn resolve(plan: &InvestmentPlan) -> Result<Self, XfingineError> {
        let start = Ym::parse(&plan.start_month, "plan.startMonth")?;
        let end = Ym::parse(&plan.end_month, "plan.endMonth")?;
        let span = start.span_to(end);
        if span < 1 {
            return Err(XfingineError::InvalidInput(format!(
                "plan.endMonth ({}) is before plan.startMonth ({})",
                plan.end_month, plan.start_month
            )));
        }
        for (field, value) in [
            ("plan.lumpsum", plan.lumpsum),
            ("plan.salaryStart", plan.salary_start),
            ("plan.salaryEnd", plan.salary_end),
        ] {
            if value < 0.0 {
                return Err(XfingineError::InvalidInput(format!(
                    "{field} cannot be negative, got {value}"
                )));
            }
        }

        let months = span as u32;
        // Contribution years, the same ceiling the UI's `planYears` takes.
        let years = months.div_ceil(12).max(1);
        let steps = years.saturating_sub(1);

        // One end of the salary's travel is entered and the other follows.
        let salary_end = match plan.salary_by {
            SalaryBy::Ending => plan.salary_end,
            SalaryBy::Growth => {
                plan.salary_start * (1.0 + plan.salary_growth / 100.0).powi(steps as i32)
            }
        };

        let tax_rate = (plan.tax_rate / 100.0).clamp(0.0, 1.0);

        let mut rows = Vec::with_capacity(years as usize);
        let mut monthly = Vec::with_capacity(years as usize);
        for year in 0..years {
            let x = if years > 1 {
                year as f64 / (years - 1) as f64
            } else {
                0.0
            };
            let salary_year = along(plan.salary_curve, plan.salary_start, salary_end, x);
            let salary = salary_year / 12.0;
            let rate = along(plan.rate_curve, plan.rate_start, plan.rate_end, x) / 100.0;
            let tax = salary * tax_rate;
            let invested = (salary - tax) * rate;

            rows.push(PlanYear {
                year,
                from: start.plus(year * 12).label(),
                salary_year: to_rupees(salary_year),
                salary: to_rupees(salary),
                tax: to_rupees(tax),
                rate,
                monthly: to_rupees(invested),
                spent: to_rupees(salary - tax - invested),
            });
            monthly.push(invested);
        }

        Ok(Self {
            start,
            months,
            rows,
            monthly,
            lumpsum: plan.lumpsum,
        })
    }

    /// What goes in `k` months after the plan's first contribution month: the
    /// lumpsum with the first instalment, then that year's monthly investment,
    /// and nothing once the plan's last month has passed.
    pub fn contribution_at(&self, k: i64) -> f64 {
        if k < 0 || k >= self.months as i64 {
            return 0.0;
        }
        let lumpsum = if k == 0 { self.lumpsum } else { 0.0 };
        lumpsum + self.monthly[(k / 12) as usize]
    }

    /// The contribution in a given month of the run, which may start before or
    /// end after the plan's own months.
    pub fn contribution_in(&self, month: Ym) -> f64 {
        self.contribution_at(self.start.span_to(month) - 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn default_plan() -> InvestmentPlan {
        // plan.js's DEFAULT_PLAN, the one the UI's mock results are built on.
        InvestmentPlan {
            lumpsum: 1_000_000.0,
            salary_start: 1_500_000.0,
            salary_by: SalaryBy::Growth,
            salary_growth: 10.0,
            salary_end: 9_000_000.0,
            salary_curve: Curve::Compound,
            tax_rate: 20.0,
            rate_start: 30.0,
            rate_end: 50.0,
            rate_curve: Curve::SCurve,
            start_month: "2007-01".to_string(),
            end_month: "2026-09".to_string(),
        }
    }

    #[test]
    fn curves_start_and_end_where_they_should() {
        for curve in [
            Curve::Compound,
            Curve::Linear,
            Curve::FastEarly,
            Curve::FastLate,
            Curve::SCurve,
        ] {
            assert!(
                (along(curve, 10.0, 50.0, 0.0) - 10.0).abs() < 1e-9,
                "{curve:?}"
            );
            assert!(
                (along(curve, 10.0, 50.0, 1.0) - 50.0).abs() < 1e-9,
                "{curve:?}"
            );
        }
        // Compound with a zero end has no ratio to follow, so it goes straight.
        assert!((along(Curve::Compound, 0.0, 100.0, 0.5) - 50.0).abs() < 1e-9);
    }

    #[test]
    fn s_curve_is_slow_then_fast_then_settling() {
        let early = along(Curve::SCurve, 0.0, 1.0, 0.2);
        let middle = along(Curve::SCurve, 0.0, 1.0, 0.5);
        let late = along(Curve::SCurve, 0.0, 1.0, 0.8);
        assert!(early < 0.2, "slow out of the gate");
        assert!(
            (middle - 0.5).abs() < 1e-12,
            "symmetric at the halfway mark"
        );
        assert!(late > 0.8, "most of the way there before it settles");
    }

    #[test]
    fn default_plan_matches_the_ui() {
        let resolved = ResolvedPlan::resolve(&default_plan()).unwrap();

        assert_eq!(resolved.months, 237, "2007-01 to 2026-09 inclusive");
        assert_eq!(resolved.rows.len(), 20, "20 contribution years");
        assert_eq!(resolved.rows[0].from, "2007-01");
        assert_eq!(resolved.rows[19].from, "2026-01");

        // Year 0: ₹15L a year, 20% tax, 30% of take-home.
        let first = &resolved.rows[0];
        assert_eq!(first.salary_year, 1_500_000);
        assert_eq!(first.salary, 125_000);
        assert_eq!(first.tax, 25_000);
        assert_eq!(first.monthly, 30_000, "100000 × 30%");
        assert_eq!(first.spent, 70_000);

        // Compound growth of 10% a year over 19 steps.
        let last = &resolved.rows[19];
        let expected = 1_500_000.0 * 1.1_f64.powi(19);
        assert!((last.salary_year as f64 - expected).abs() < 1.0);
        assert!((last.rate - 0.5).abs() < 1e-12, "the rate ends at 50%");

        // The lumpsum rides with the first instalment, and nothing after the end.
        assert_eq!(resolved.contribution_at(0), 1_000_000.0 + 30_000.0);
        assert_eq!(resolved.contribution_at(1), 30_000.0);
        assert_eq!(resolved.contribution_at(237), 0.0);
        assert_eq!(resolved.contribution_at(-1), 0.0);
    }

    #[test]
    fn ending_salary_and_growth_agree() {
        let mut by_growth = default_plan();
        by_growth.salary_growth = 10.0;
        let by_growth = ResolvedPlan::resolve(&by_growth).unwrap();

        let mut by_ending = default_plan();
        by_ending.salary_by = SalaryBy::Ending;
        by_ending.salary_end = 1_500_000.0 * 1.1_f64.powi(19);
        let by_ending = ResolvedPlan::resolve(&by_ending).unwrap();

        for (a, b) in by_growth.rows.iter().zip(&by_ending.rows) {
            assert!(
                (a.salary_year - b.salary_year).abs() <= 1,
                "year {}",
                a.year
            );
        }
    }

    #[test]
    fn a_backwards_plan_is_an_error() {
        let mut plan = default_plan();
        plan.start_month = "2026-09".to_string();
        plan.end_month = "2007-01".to_string();
        let error = ResolvedPlan::resolve(&plan).unwrap_err().to_string();
        assert!(error.contains("plan.endMonth"), "{error}");
    }
}
