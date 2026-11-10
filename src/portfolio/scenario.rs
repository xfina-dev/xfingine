//! Scenarios: the same history, run again with one lever moved.
//!
//! A scenario varies the asset allocation, the rebalancing strategy, or the
//! salary and savings rate, and inherits everything it leaves out. The market
//! data is deliberately *not* variable — every scenario in a sweep sees the
//! same history, which is what makes the comparison mean anything.

use crate::error::XfingineError;

use super::engine::{run_all, Prepared};
use super::model::*;
use super::plan::ResolvedPlan;

/// Run a sweep of scenarios over one base request.
///
/// An empty `scenarios` list runs the base alone, named `"Base"`, so a caller
/// can use this entry point unconditionally.
///
/// # Errors
///
/// Returns [`XfingineError::InvalidInput`] when the base request is invalid,
/// when two scenarios share a name, or when a scenario's `allocation` names an
/// asset the portfolio does not hold — a typo there would otherwise silently
/// run the base again under a different name.
pub fn compute_scenarios(request: &ScenarioRequest) -> Result<ScenarioResult, XfingineError> {
    let prepared = Prepared::new(&request.base)?;
    let base_plan = ResolvedPlan::resolve(&request.base.plan)?;

    let base_weights: Vec<f64> = request
        .base
        .assets
        .iter()
        .map(|asset| asset.weight.max(0.0))
        .collect();

    // No scenarios still means one run, so a caller never has to branch.
    if request.scenarios.is_empty() {
        let result = run_all(
            &prepared,
            &base_plan,
            &request.base.strategies,
            Some("Base"),
        )?;
        let comparison = result.comparison.clone();
        return Ok(ScenarioResult {
            scenarios: vec![ScenarioOutcome {
                name: "Base".to_string(),
                targets: prepared.assets.iter().map(|asset| asset.target).collect(),
                result,
            }],
            comparison,
        });
    }

    let mut seen: Vec<&str> = Vec::new();
    let mut outcomes = Vec::with_capacity(request.scenarios.len());
    let mut comparison = Vec::new();

    for scenario in &request.scenarios {
        if seen.contains(&scenario.name.as_str()) {
            return Err(XfingineError::InvalidInput(format!(
                "two scenarios are both named {:?}; names identify a run in the comparison",
                scenario.name
            )));
        }
        seen.push(&scenario.name);

        // --- the allocation lever ------------------------------------------
        let targets: Vec<f64> = match &scenario.allocation {
            None => prepared.assets.iter().map(|asset| asset.target).collect(),
            Some(overrides) => {
                for key in overrides.keys() {
                    if !request.base.assets.iter().any(|asset| &asset.key == key) {
                        return Err(XfingineError::InvalidInput(format!(
                            "scenario {:?} allocates to {key:?}, which the portfolio does not hold",
                            scenario.name
                        )));
                    }
                }
                let weights: Vec<f64> = request
                    .base
                    .assets
                    .iter()
                    .zip(&base_weights)
                    .map(|(asset, base)| {
                        overrides
                            .get(&asset.key)
                            .copied()
                            .map(|w| w.max(0.0))
                            .unwrap_or(*base)
                    })
                    .collect();
                let total: f64 = weights.iter().sum();
                if total <= 0.0 {
                    return Err(XfingineError::InvalidInput(format!(
                        "scenario {:?} leaves every weight at zero",
                        scenario.name
                    )));
                }
                weights.iter().map(|w| w / total).collect()
            }
        };

        let varied = prepared.with_targets(&targets);

        // --- the salary and savings-rate levers -----------------------------
        let plan = match &scenario.plan {
            None => base_plan.clone(),
            Some(overrides) => {
                ResolvedPlan::resolve(&apply_plan_override(&request.base.plan, overrides))?
            }
        };

        // --- the rebalancing lever ------------------------------------------
        let strategies = scenario
            .strategies
            .as_deref()
            .unwrap_or(&request.base.strategies);
        if strategies.is_empty() {
            return Err(XfingineError::InvalidInput(format!(
                "scenario {:?} has an empty strategies list",
                scenario.name
            )));
        }

        let result = run_all(&varied, &plan, strategies, Some(&scenario.name))?;
        comparison.extend(result.comparison.iter().cloned());
        outcomes.push(ScenarioOutcome {
            name: scenario.name.clone(),
            targets,
            result,
        });
    }

    Ok(ScenarioResult {
        scenarios: outcomes,
        comparison,
    })
}

/// A copy of the base plan with a scenario's changes folded in.
fn apply_plan_override(base: &InvestmentPlan, overrides: &PlanOverride) -> InvestmentPlan {
    let mut plan = base.clone();
    if let Some(value) = overrides.lumpsum {
        plan.lumpsum = value;
    }
    if let Some(value) = overrides.salary_start {
        plan.salary_start = value;
    }
    if let Some(value) = overrides.salary_by {
        plan.salary_by = value;
    }
    if let Some(value) = overrides.salary_growth {
        plan.salary_growth = value;
    }
    if let Some(value) = overrides.salary_end {
        plan.salary_end = value;
    }
    if let Some(value) = overrides.salary_curve {
        plan.salary_curve = value;
    }
    if let Some(value) = overrides.tax_rate {
        plan.tax_rate = value;
    }
    if let Some(value) = overrides.rate_start {
        plan.rate_start = value;
    }
    if let Some(value) = overrides.rate_end {
        plan.rate_end = value;
    }
    if let Some(value) = overrides.rate_curve {
        plan.rate_curve = value;
    }
    plan
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_override_changes_only_what_it_names() {
        let base = InvestmentPlan {
            lumpsum: 1_000_000.0,
            salary_start: 1_500_000.0,
            salary_by: SalaryBy::Growth,
            salary_growth: 10.0,
            salary_end: 0.0,
            salary_curve: Curve::Compound,
            tax_rate: 20.0,
            rate_start: 30.0,
            rate_end: 50.0,
            rate_curve: Curve::SCurve,
            start_month: "2007-01".to_string(),
            end_month: "2026-09".to_string(),
        };

        let changed = apply_plan_override(
            &base,
            &PlanOverride {
                rate_start: Some(40.0),
                rate_end: Some(60.0),
                ..PlanOverride::default()
            },
        );

        assert_eq!(changed.rate_start, 40.0);
        assert_eq!(changed.rate_end, 60.0);
        assert_eq!(changed.salary_start, base.salary_start, "inherited");
        assert_eq!(changed.lumpsum, base.lumpsum, "inherited");
        assert_eq!(changed.start_month, base.start_month, "inherited");
    }
}
