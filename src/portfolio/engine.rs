//! The simulation: money in, rebalancing rules applied, results out.
//!
//! One pass per strategy over the same contributions and the same market data,
//! so the only thing separating two runs is the rebalancing rule — which is the
//! whole question the Portfolio Engine exists to answer.

use crate::error::XfingineError;
use crate::num::to_rupees;

use super::metrics;
use super::model::*;
use super::plan::ResolvedPlan;
use super::ym::{month_number, Ym};

/// The ceiling on a run, so a typo in `months` cannot ask for a simulation
/// that never ends. 1200 months is a hundred years.
pub const MAX_RUN_MONTHS: u32 = 1200;

// ---------------------------------------------------------------------------
// Holdings: a lot ledger, so a sale can be taxed honestly
// ---------------------------------------------------------------------------

/// One purchase, and what it has grown to.
///
/// Gains are only real against what was paid, so the engine cannot collapse a
/// holding into a single number: it needs to know when each slice was bought
/// (for the twelve-month long-term rule) and what it cost (for the gain).
#[derive(Debug, Clone)]
struct Lot {
    /// The month of the run this was bought in.
    month: u32,
    /// What was paid.
    cost: f64,
    /// What it is worth now.
    value: f64,
}

/// One asset's position: its lots, newest last.
#[derive(Debug, Clone, Default)]
struct Holding {
    lots: Vec<Lot>,
}

impl Holding {
    fn value(&self) -> f64 {
        self.lots.iter().map(|lot| lot.value).sum()
    }

    fn cost(&self) -> f64 {
        self.lots.iter().map(|lot| lot.cost).sum()
    }

    fn buy(&mut self, month: u32, amount: f64) {
        if amount > 0.0 {
            self.lots.push(Lot {
                month,
                cost: amount,
                value: amount,
            });
        }
    }

    /// Apply a month's return to every lot.
    fn grow(&mut self, factor: f64) {
        for lot in &mut self.lots {
            lot.value *= factor;
        }
    }

    /// Is this lot old enough to be a long-term holding in `month`?
    fn long_term(lot: &Lot, month: u32) -> bool {
        month >= lot.month + 12
    }

    /// How much could be sold in `month` under the long-term restriction.
    fn sellable(&self, month: u32, long_term_only: bool) -> f64 {
        self.lots
            .iter()
            .filter(|lot| !long_term_only || Self::long_term(lot, month))
            .map(|lot| lot.value)
            .sum()
    }

    /// Sell up to `amount`, oldest lot first, and report what was actually
    /// sold and the gain that realises.
    ///
    /// Oldest first is both the usual tax convention and the order that frees
    /// the most long-term holdings, so a `ltcgOnly` strategy is not starved.
    fn sell(&mut self, month: u32, amount: f64, long_term_only: bool) -> (f64, f64) {
        let mut remaining = amount;
        let mut sold = 0.0;
        let mut gain = 0.0;

        for lot in &mut self.lots {
            if remaining <= 0.0 {
                break;
            }
            if long_term_only && !Self::long_term(lot, month) {
                continue;
            }
            if lot.value <= 0.0 {
                continue;
            }
            let take = remaining.min(lot.value);
            let share = take / lot.value;
            let cost = lot.cost * share;
            lot.value -= take;
            lot.cost -= cost;
            remaining -= take;
            sold += take;
            gain += take - cost;
        }

        self.lots.retain(|lot| lot.value > 1e-9);
        (sold, gain)
    }
}

// ---------------------------------------------------------------------------
// Prepared request
// ---------------------------------------------------------------------------

/// A request checked over and resolved: the calendar worked out, the weights
/// normalised, the market data turned into monthly returns.
///
/// Built once and reused by every strategy and every scenario, so the
/// validation and the differencing happen exactly once.
pub(super) struct Prepared {
    pub start: Ym,
    pub months: u32,
    pub assets: Vec<AssetSummary>,
    /// `returns[asset][month]`, as fractions.
    pub returns: Vec<Vec<f64>>,
    /// The asset keys, in order, for band lookups.
    keys: Vec<String>,
    pub inflation: f64,
    monthly_inflation: f64,
    tax: f64,
    risk_free_monthly: f64,
    risk_free_monthly_real: f64,
}

impl Prepared {
    pub(super) fn new(request: &PortfolioRequest) -> Result<Self, XfingineError> {
        if request.months == 0 {
            return Err(XfingineError::InvalidInput(
                "months must be at least 1".into(),
            ));
        }
        if request.months > MAX_RUN_MONTHS {
            return Err(XfingineError::TenureTooLong {
                months: request.months as u64,
                max: MAX_RUN_MONTHS,
            });
        }
        if request.assets.is_empty() {
            return Err(XfingineError::InvalidInput(
                "assets must hold at least one asset".into(),
            ));
        }
        if request.strategies.is_empty() {
            return Err(XfingineError::InvalidInput(
                "strategies must hold at least one strategy".into(),
            ));
        }
        for (field, value) in [
            ("inflationPct", request.inflation_pct),
            ("capitalGainsTaxPct", request.capital_gains_tax_pct),
        ] {
            if value < 0.0 {
                return Err(XfingineError::InvalidInput(format!(
                    "{field} cannot be negative, got {value}"
                )));
            }
        }

        let start = Ym::parse(&request.start_month, "startMonth")?;
        let months = request.months;

        // Normalise the weights over the assets that have a positive one. An
        // asset at zero stays in the result — the legend still lists it — but
        // the engine never buys it.
        let total: f64 = request
            .assets
            .iter()
            .map(|asset| asset.weight.max(0.0))
            .sum();
        if total <= 0.0 {
            return Err(XfingineError::InvalidInput(
                "at least one asset must have a positive weight".into(),
            ));
        }

        let mut assets = Vec::with_capacity(request.assets.len());
        let mut keys = Vec::with_capacity(request.assets.len());
        let mut returns = Vec::with_capacity(request.assets.len());

        for asset in &request.assets {
            if keys.contains(&asset.key) {
                return Err(XfingineError::InvalidInput(format!(
                    "assets has two entries with the key {:?}",
                    asset.key
                )));
            }
            assets.push(AssetSummary {
                key: asset.key.clone(),
                name: asset.name.clone().unwrap_or_else(|| asset.key.clone()),
                target: asset.weight.max(0.0) / total,
                color: asset.color.clone(),
            });
            keys.push(asset.key.clone());
            returns.push(monthly_returns(asset, months)?);
        }

        let inflation = request.inflation_pct / 100.0;
        let risk_free = request.risk_free_pct / 100.0;

        Ok(Self {
            start,
            months,
            assets,
            returns,
            keys,
            inflation,
            monthly_inflation: (1.0 + inflation).powf(1.0 / 12.0),
            tax: request.capital_gains_tax_pct / 100.0,
            risk_free_monthly: (1.0 + risk_free).powf(1.0 / 12.0) - 1.0,
            risk_free_monthly_real: ((1.0 + risk_free) / (1.0 + inflation)).powf(1.0 / 12.0) - 1.0,
        })
    }

    /// Replace the target weights, for a scenario that varies the allocation.
    pub(super) fn with_targets(&self, targets: &[f64]) -> Self {
        let mut assets = self.assets.clone();
        for (asset, target) in assets.iter_mut().zip(targets) {
            asset.target = *target;
        }
        Self {
            start: self.start,
            months: self.months,
            assets,
            returns: self.returns.clone(),
            keys: self.keys.clone(),
            inflation: self.inflation,
            monthly_inflation: self.monthly_inflation,
            tax: self.tax,
            risk_free_monthly: self.risk_free_monthly,
            risk_free_monthly_real: self.risk_free_monthly_real,
        }
    }

    fn targets(&self) -> Vec<f64> {
        self.assets.iter().map(|asset| asset.target).collect()
    }
}

/// Turn one asset's market data into monthly returns.
///
/// A price series is differenced into returns; a return series is taken as it
/// is. Exactly one of the two must be present — guessing between them would
/// hide a caller's mistake behind plausible-looking output.
fn monthly_returns(asset: &AssetInput, months: u32) -> Result<Vec<f64>, XfingineError> {
    let needed = months as usize;
    match (&asset.prices, &asset.returns) {
        (Some(_), Some(_)) => Err(XfingineError::InvalidInput(format!(
            "asset {:?} has both prices and returns; supply one",
            asset.key
        ))),
        (None, None) => Err(XfingineError::InvalidInput(format!(
            "asset {:?} has neither prices nor returns",
            asset.key
        ))),
        (None, Some(returns)) => {
            if returns.len() < needed {
                return Err(XfingineError::InvalidInput(format!(
                    "asset {:?} has {} monthly returns but the run is {months} months",
                    asset.key,
                    returns.len()
                )));
            }
            for (month, value) in returns.iter().take(needed).enumerate() {
                if !value.is_finite() {
                    return Err(XfingineError::InvalidInput(format!(
                        "asset {:?} has a non-finite return in month {month}",
                        asset.key
                    )));
                }
                if *value <= -1.0 {
                    return Err(XfingineError::InvalidInput(format!(
                        "asset {:?} returns {value} in month {month}, which would wipe the holding out completely",
                        asset.key
                    )));
                }
            }
            Ok(returns[..needed].to_vec())
        }
        (Some(prices), None) => {
            if prices.len() < needed + 1 {
                return Err(XfingineError::InvalidInput(format!(
                    "asset {:?} has {} prices but a {months}-month run needs {} \
                     (the level at the start, then one per month)",
                    asset.key,
                    prices.len(),
                    needed + 1
                )));
            }
            let mut out = Vec::with_capacity(needed);
            for month in 0..needed {
                let (from, to) = (prices[month], prices[month + 1]);
                if !(from.is_finite() && to.is_finite()) || from <= 0.0 || to <= 0.0 {
                    return Err(XfingineError::InvalidInput(format!(
                        "asset {:?} has a non-positive price at index {month}; \
                         a level series must stay above zero",
                        asset.key
                    )));
                }
                out.push(to / from - 1.0);
            }
            Ok(out)
        }
    }
}

// ---------------------------------------------------------------------------
// Public entry points
// ---------------------------------------------------------------------------

/// Run one backtest.
///
/// Every strategy in the request is run over the same contributions and the
/// same market data, and the result carries the comparison across them.
///
/// # Errors
///
/// Returns [`XfingineError::InvalidInput`] naming the offending field — in the
/// `camelCase` spelling the caller passed — when the calendar does not line up,
/// the weights are all zero, or an asset's series is too short for the run.
pub fn compute(request: &PortfolioRequest) -> Result<PortfolioResult, XfingineError> {
    let prepared = Prepared::new(request)?;
    let plan = ResolvedPlan::resolve(&request.plan)?;
    run_all(&prepared, &plan, &request.strategies, None)
}

/// Run every strategy of a prepared request against a resolved plan.
pub(super) fn run_all(
    prepared: &Prepared,
    plan: &ResolvedPlan,
    strategies: &[Strategy],
    scenario: Option<&str>,
) -> Result<PortfolioResult, XfingineError> {
    let months = prepared.months as usize;

    // The contribution path is the same for every strategy, so it is worked
    // out once.
    let mut contributions = Vec::with_capacity(months);
    for m in 0..prepared.months {
        contributions.push(plan.contribution_in(prepared.start.plus(m)));
    }

    let to_today: Vec<f64> = (0..months)
        .map(|m| (1.0 + prepared.inflation).powf((months - 1 - m) as f64 / 12.0))
        .collect();

    // Invested is the running total of the contributions **as reported** —
    // each month's rupee figure, summed. Rounding the sum instead would leave
    // a table whose own column does not add up to its total, which is worse
    // than the fraction of a rupee this gives away over a twenty-year run.
    let contribution_rupees: Vec<i64> = contributions.iter().copied().map(to_rupees).collect();
    let mut invested = Vec::with_capacity(months);
    let mut invested_today = Vec::with_capacity(months);
    {
        let mut running = 0_i64;
        let mut running_today = 0_i64;
        for m in 0..months {
            running += contribution_rupees[m];
            running_today += to_rupees(contributions[m] * to_today[m]);
            invested.push(running as f64);
            invested_today.push(running_today as f64);
        }
    }

    let month_labels: Vec<String> = (0..prepared.months)
        .map(|m| prepared.start.plus(m).label())
        .collect();

    let shared = Shared {
        contributions: &contributions,
        invested: &invested,
        invested_today: &invested_today,
        to_today: &to_today,
        month_labels: &month_labels,
    };

    let mut runs = Vec::with_capacity(strategies.len());
    for strategy in strategies {
        runs.push(simulate(prepared, &shared, strategy)?);
    }

    let comparison = runs
        .iter()
        .map(|run| ComparisonRow {
            id: run.id.clone(),
            label: run.label.clone(),
            scenario: scenario.map(str::to_string),
            final_value: run.metrics.final_value,
            post_tax: run.metrics.post_tax,
            invested: run.metrics.invested,
            xirr: run.metrics.xirr,
            xirr_real: run.metrics.xirr_real,
            twr: run.metrics.twr,
            mdd: run.metrics.mdd,
            vol: run.metrics.vol,
            sharpe: run.metrics.sharpe,
            sortino: run.metrics.sortino,
            calmar: run.metrics.calmar,
            taxes_paid: run.metrics.taxes_paid,
            turnover: run.metrics.turnover,
            trades: run.metrics.trades,
        })
        .collect();

    Ok(PortfolioResult {
        start_month: prepared.start.label(),
        months: prepared.months,
        assets: prepared.assets.clone(),
        plan: plan.rows.clone(),
        month_labels,
        contributions: contribution_rupees,
        invested: invested.iter().copied().map(to_rupees).collect(),
        invested_today: invested_today.iter().copied().map(to_rupees).collect(),
        to_today,
        runs,
        comparison,
    })
}

/// What every strategy of one request shares.
struct Shared<'a> {
    contributions: &'a [f64],
    invested: &'a [f64],
    invested_today: &'a [f64],
    to_today: &'a [f64],
    month_labels: &'a [String],
}

// ---------------------------------------------------------------------------
// One strategy's pass
// ---------------------------------------------------------------------------

/// What a rebalance decided to do in one month.
#[derive(Debug, Default)]
struct Rebalance {
    /// How much to raise by selling, per asset.
    sell: Vec<f64>,
    /// Why, in a few words.
    note: &'static str,
    /// Whether only long-term holdings may be sold.
    long_term_only: bool,
}

fn simulate(
    prepared: &Prepared,
    shared: &Shared<'_>,
    strategy: &Strategy,
) -> Result<StrategyRun, XfingineError> {
    let months = prepared.months as usize;
    let count = prepared.assets.len();
    let targets = prepared.targets();

    // Calendar strategies need their month as a number, and a bad month name
    // should fail before the simulation starts rather than silently never
    // rebalancing.
    let calendar_months: Vec<u32> = match strategy {
        Strategy::Calendar(settings) => {
            let first = month_number(&settings.month, "calendar.month")?;
            match settings.frequency {
                CalendarFrequency::Annual => vec![first],
                CalendarFrequency::HalfYearly => vec![first, (first + 5) % 12 + 1],
            }
        }
        _ => Vec::new(),
    };
    if let Strategy::Perpetual(settings) = strategy {
        if settings.sell_months == 0 {
            return Err(XfingineError::InvalidInput(
                "perpetual.sellMonths must be at least 1".into(),
            ));
        }
        if settings.min_drift > settings.max_drift {
            return Err(XfingineError::InvalidInput(format!(
                "perpetual.minDrift ({}) cannot exceed perpetual.maxDrift ({})",
                settings.min_drift, settings.max_drift
            )));
        }
    }
    if let Strategy::Threshold(settings) = strategy {
        for key in settings.range_own.keys() {
            if !prepared.keys.iter().any(|existing| existing == key) {
                return Err(XfingineError::InvalidInput(format!(
                    "threshold.rangeOwn names {key:?}, which the portfolio does not hold"
                )));
            }
        }
    }

    let mut holdings = vec![Holding::default(); count];

    let mut value = Vec::with_capacity(months);
    let mut index = Vec::with_capacity(months);
    let mut monthly_returns = Vec::with_capacity(months);
    let mut allocation = Vec::with_capacity(months);
    let mut drift_rows = Vec::with_capacity(months);
    let mut sold_by_month = vec![0.0; months];
    let mut transactions = Vec::new();
    let mut rebalances = Vec::new();

    let mut running_index = 1.0_f64;
    let mut previous_value = 0.0_f64;
    let mut realised_gains = 0.0_f64;
    let mut taxes_paid = 0.0_f64;
    let mut taxes_paid_today = 0.0_f64;
    let mut total_sold = 0.0_f64;
    let mut trades = 0_u32;

    // Perpetual's selling programme: how many months of it are left to run.
    let mut programme_left = 0_u32;

    // The month index drives half a dozen parallel series, so it is the loop
    // variable rather than any one of them.
    #[allow(clippy::needless_range_loop)]
    for m in 0..months {
        let month = prepared.start.plus(m as u32);
        let label = &shared.month_labels[m];
        let contribution = shared.contributions[m];

        // --- 1. New money arrives and is allocated -------------------------
        if contribution > 0.0 {
            transactions.push(Transaction {
                index: m as u32,
                month: label.clone(),
                event: TransactionEvent::Contribution,
                asset: None,
                amount: to_rupees(contribution),
                note: if m == 0 {
                    "lumpsum and first month".to_string()
                } else {
                    "monthly".to_string()
                },
            });

            let current: Vec<f64> = holdings.iter().map(Holding::value).collect();
            let buys = match strategy {
                // Perpetual steers new money to whatever is underweight, so it
                // can often restore the targets without selling anything.
                Strategy::Perpetual(_) => steer_to_underweights(&current, &targets, contribution),
                _ => targets.iter().map(|t| contribution * t).collect(),
            };

            for (k, amount) in buys.iter().enumerate() {
                if *amount <= 0.0 {
                    continue;
                }
                holdings[k].buy(m as u32, *amount);
                let rupees = to_rupees(*amount);
                if rupees == 0 {
                    // A sub-rupee slice is still bought — the value is real —
                    // but a ₹0 row in the log is noise, not a trade.
                    continue;
                }
                transactions.push(Transaction {
                    index: m as u32,
                    month: label.clone(),
                    event: TransactionEvent::Buy,
                    asset: Some(prepared.assets[k].name.clone()),
                    amount: rupees,
                    note: match strategy {
                        Strategy::Perpetual(_) => "to underweights".to_string(),
                        _ => format!("{} target", percent(targets[k] * 100.0)),
                    },
                });
            }
        }

        // --- 2. The market moves -------------------------------------------
        for (k, holding) in holdings.iter_mut().enumerate() {
            holding.grow(1.0 + prepared.returns[k][m]);
        }
        let total: f64 = holdings.iter().map(Holding::value).sum();

        // The time-weighted return of the month: what the portfolio earned on
        // the money it was holding, with the new contribution in the base so
        // that fresh money cannot read as a gain.
        let base = previous_value + contribution;
        let factor = if base > 0.0 { total / base } else { 1.0 };
        monthly_returns.push(factor - 1.0);
        running_index *= factor;

        // --- 3. Rebalance, if the rule says so -----------------------------
        let drift_before = drift_of(&holdings, &targets, total);
        let decision = decide(
            strategy,
            m as u32,
            month,
            &calendar_months,
            &holdings,
            &targets,
            total,
            &drift_before,
            prepared,
            &mut programme_left,
        );

        if let Some(decision) = decision {
            let (sold, gain) = execute(
                &mut holdings,
                m as u32,
                &decision,
                &targets,
                prepared,
                label,
                &mut transactions,
                &mut trades,
            );
            if sold > 0.0 {
                rebalances.push(m as u32);
                sold_by_month[m] = sold;
                total_sold += sold;
                realised_gains += gain;
                let tax = prepared.tax * gain.max(0.0);
                taxes_paid += tax;
                taxes_paid_today += tax * shared.to_today[m];
            }
        }

        // --- 4. Record the month -------------------------------------------
        let closing: Vec<f64> = holdings.iter().map(Holding::value).collect();
        let closing_total: f64 = closing.iter().sum();

        value.push(closing_total);
        index.push(running_index);

        let weights: Vec<f64> = closing
            .iter()
            .map(|v| {
                if closing_total > 0.0 {
                    v / closing_total
                } else {
                    0.0
                }
            })
            .collect();
        let drift: Vec<f64> = weights.iter().zip(&targets).map(|(w, t)| w - t).collect();
        let drift_total = drift.iter().filter(|d| **d > 0.0).sum();

        allocation.push(AllocationRow {
            index: m as u32,
            weights,
        });
        drift_rows.push(DriftRow {
            index: m as u32,
            drift,
            total: drift_total,
        });

        previous_value = closing_total;
    }

    // --- 5. Statistics -----------------------------------------------------
    let final_value = *value.last().expect("at least one month");
    let drawdown = metrics::drawdowns(&index);

    let index_real: Vec<f64> = index
        .iter()
        .enumerate()
        .map(|(m, x)| x / prepared.monthly_inflation.powi(m as i32 + 1))
        .collect();
    let drawdown_real = metrics::drawdowns(&index_real);

    let real_returns: Vec<f64> = monthly_returns
        .iter()
        .map(|r| (1.0 + r) / prepared.monthly_inflation - 1.0)
        .collect();

    let twr = if months > 0 && running_index > 0.0 {
        running_index.powf(12.0 / months as f64) - 1.0
    } else {
        0.0
    };
    let twr_real = metrics::real_rate(twr, prepared.inflation);

    let xirr = metrics::xirr(shared.contributions, final_value);
    let mdd = metrics::max_drawdown(&drawdown);
    let mdd_real = metrics::max_drawdown(&drawdown_real);

    let invested_total = *shared.invested.last().unwrap_or(&0.0);
    let cost_basis: f64 = holdings.iter().map(Holding::cost).sum();
    let unrealised = (final_value - cost_basis).max(0.0);
    let exit_tax = prepared.tax * unrealised;

    // Turnover: what rebalancing sold, against the average portfolio value,
    // per year — the figure a fund reports.
    let average_value = if months > 0 {
        value.iter().sum::<f64>() / months as f64
    } else {
        0.0
    };
    let years = months as f64 / 12.0;
    let turnover = if average_value > 0.0 && years > 0.0 {
        total_sold / average_value / years
    } else {
        0.0
    };

    // The headline figures are derived from one another in rounded rupees, so
    // the summary a reader adds up by hand comes to what the engine reports.
    let final_rupees = to_rupees(final_value);
    let invested_rupees = to_rupees(invested_total);
    let exit_tax_rupees = to_rupees(exit_tax);

    let yearly = year_rows(prepared, shared, &value, &sold_by_month);
    let monthly = month_rows(shared, &value, &sold_by_month);
    let returns = year_returns(prepared, &monthly_returns);

    Ok(StrategyRun {
        id: strategy.id().to_string(),
        name: strategy.name().to_string(),
        label: strategy.label(),
        value: value.iter().copied().map(to_rupees).collect(),
        index,
        drawdown: drawdown.clone(),
        drawdown_real: drawdown_real.clone(),
        allocation,
        drift: drift_rows,
        yearly,
        monthly,
        transactions,
        returns,
        rebalances,
        metrics: RunMetrics {
            final_value: final_rupees,
            invested: invested_rupees,
            invested_today: to_rupees(*shared.invested_today.last().unwrap_or(&0.0)),
            growth: final_rupees - invested_rupees,
            xirr,
            xirr_real: metrics::real_rate(xirr, prepared.inflation),
            twr,
            twr_real,
            mdd,
            mdd_real,
            episodes: metrics::episodes(&drawdown),
            episodes_real: metrics::episodes(&drawdown_real),
            vol: metrics::volatility(&monthly_returns),
            vol_real: metrics::volatility(&real_returns),
            sharpe: metrics::sharpe(&monthly_returns, prepared.risk_free_monthly),
            sharpe_real: metrics::sharpe(&real_returns, prepared.risk_free_monthly_real),
            sortino: metrics::sortino(&monthly_returns, prepared.risk_free_monthly),
            sortino_real: metrics::sortino(&real_returns, prepared.risk_free_monthly_real),
            calmar: metrics::calmar(twr, mdd),
            calmar_real: metrics::calmar(twr_real, mdd_real),
            realised_gains: to_rupees(realised_gains),
            taxes_paid: to_rupees(taxes_paid),
            taxes_paid_today: to_rupees(taxes_paid_today),
            unrealised_gains: to_rupees(unrealised),
            exit_tax: exit_tax_rupees,
            post_tax: final_rupees - exit_tax_rupees,
            turnover,
            trades,
        },
    })
}

/// Format a weight the way a transaction note reads: `25%`, not `25.0000001%`.
fn percent(value: f64) -> String {
    let rounded = (value * 10.0).round() / 10.0;
    if rounded.fract() == 0.0 {
        format!("{}%", rounded as i64)
    } else {
        format!("{rounded}%")
    }
}

/// Each asset's weight minus its target.
fn drift_of(holdings: &[Holding], targets: &[f64], total: f64) -> Vec<f64> {
    holdings
        .iter()
        .zip(targets)
        .map(|(holding, target)| {
            if total > 0.0 {
                holding.value() / total - target
            } else {
                0.0
            }
        })
        .collect()
}

/// Send new money where the portfolio is short, so the targets are restored
/// without a sale — the move perpetual rebalancing is built on.
///
/// Anything left once every shortfall is filled is split by target weight.
fn steer_to_underweights(current: &[f64], targets: &[f64], amount: f64) -> Vec<f64> {
    let total: f64 = current.iter().sum::<f64>() + amount;
    let shortfalls: Vec<f64> = current
        .iter()
        .zip(targets)
        .map(|(value, target)| (target * total - value).max(0.0))
        .collect();
    let wanted: f64 = shortfalls.iter().sum();

    if wanted <= 0.0 {
        return targets.iter().map(|t| amount * t).collect();
    }
    if wanted >= amount {
        // Not enough to fill every gap: close them in proportion.
        return shortfalls.iter().map(|s| amount * s / wanted).collect();
    }
    // Every gap closed, and the remainder spread by target weight.
    let spare = amount - wanted;
    shortfalls
        .iter()
        .zip(targets)
        .map(|(shortfall, target)| shortfall + spare * target)
        .collect()
}

/// What to sell this month, if anything.
#[allow(clippy::too_many_arguments)]
fn decide(
    strategy: &Strategy,
    m: u32,
    month: Ym,
    calendar_months: &[u32],
    holdings: &[Holding],
    targets: &[f64],
    total: f64,
    drift: &[f64],
    prepared: &Prepared,
    programme_left: &mut u32,
) -> Option<Rebalance> {
    if total <= 0.0 {
        return None;
    }

    match strategy {
        Strategy::Hold => None,

        Strategy::Calendar(_) => {
            // Never in the very first month: there is nothing to restore yet.
            if m == 0 || !calendar_months.contains(&month.month) {
                return None;
            }
            Some(Rebalance {
                sell: full_restore(holdings, targets, total),
                note: "scheduled rebalance",
                long_term_only: false,
            })
        }

        Strategy::Threshold(settings) => {
            let breached = drift.iter().enumerate().any(|(k, d)| {
                let band = settings
                    .range_own
                    .get(&prepared.keys[k])
                    .copied()
                    .unwrap_or(settings.band_all)
                    / 100.0;
                let limit = match settings.band_type {
                    BandType::Absolute => band,
                    BandType::Relative => band * targets[k],
                };
                limit > 0.0 && d.abs() > limit
            });
            if !breached {
                return None;
            }
            Some(Rebalance {
                sell: full_restore(holdings, targets, total),
                note: "outside its range",
                long_term_only: false,
            })
        }

        Strategy::Perpetual(settings) => {
            let total_drift: f64 = drift.iter().filter(|d| **d > 0.0).sum();
            let floor = settings.min_drift / 100.0;
            let ceiling = settings.max_drift / 100.0;

            if *programme_left == 0 && total_drift > ceiling {
                // The portfolio has wandered too far: start selling it back.
                *programme_left = settings.sell_months;
            }
            if *programme_left == 0 {
                return None;
            }
            if total_drift <= floor {
                *programme_left = 0;
                return None;
            }

            // Close this month's share of the distance back to the floor, so
            // the whole correction is spread over `sellMonths` months rather
            // than landing as one taxable sale.
            let gap = (total_drift - floor) * total;
            let slice = gap / *programme_left as f64;
            *programme_left -= 1;

            let overweight: f64 = drift.iter().filter(|d| **d > 0.0).sum();
            if overweight <= 0.0 {
                return None;
            }
            let sell = drift
                .iter()
                .map(|d| {
                    if *d > 0.0 {
                        slice * d / overweight
                    } else {
                        0.0
                    }
                })
                .collect();

            Some(Rebalance {
                sell,
                note: "portfolio drift above the limit",
                long_term_only: settings.ltcg_only,
            })
        }
    }
}

/// How much of each asset a full return to target would sell.
fn full_restore(holdings: &[Holding], targets: &[f64], total: f64) -> Vec<f64> {
    holdings
        .iter()
        .zip(targets)
        .map(|(holding, target)| (holding.value() - target * total).max(0.0))
        .collect()
}

/// Carry out a rebalance: sell what the rule asked for, and put the proceeds
/// into whatever is short.
#[allow(clippy::too_many_arguments)]
fn execute(
    holdings: &mut [Holding],
    m: u32,
    decision: &Rebalance,
    targets: &[f64],
    prepared: &Prepared,
    label: &str,
    transactions: &mut Vec<Transaction>,
    trades: &mut u32,
) -> (f64, f64) {
    let mut proceeds = 0.0;
    let mut gains = 0.0;

    for (k, wanted) in decision.sell.iter().enumerate() {
        if *wanted <= 0.0 {
            continue;
        }
        let available = holdings[k].sellable(m, decision.long_term_only);
        let amount = wanted.min(available);
        if amount <= 0.0 {
            // Nothing eligible to sell — under `ltcgOnly` the rule simply
            // waits rather than taking a short-term gain.
            continue;
        }
        let (sold, gain) = holdings[k].sell(m, amount, decision.long_term_only);
        if sold <= 0.0 {
            continue;
        }
        proceeds += sold;
        gains += gain;
        let rupees = to_rupees(sold);
        if rupees == 0 {
            continue;
        }
        *trades += 1;
        transactions.push(Transaction {
            index: m,
            month: label.to_string(),
            event: TransactionEvent::Sell,
            asset: Some(prepared.assets[k].name.clone()),
            amount: -rupees,
            note: match decision.note {
                "outside its range" => format!("{} outside its range", prepared.assets[k].name),
                note => note.to_string(),
            },
        });
    }

    if proceeds <= 0.0 {
        return (0.0, 0.0);
    }

    // The proceeds go to whatever is furthest below its target.
    let current: Vec<f64> = holdings.iter().map(Holding::value).collect();
    let total: f64 = current.iter().sum::<f64>() + proceeds;
    let shortfalls: Vec<f64> = current
        .iter()
        .zip(targets)
        .map(|(value, target)| (target * total - value).max(0.0))
        .collect();
    let wanted: f64 = shortfalls.iter().sum();

    let buys: Vec<f64> = if wanted > 0.0 {
        shortfalls.iter().map(|s| proceeds * s / wanted).collect()
    } else {
        targets.iter().map(|t| proceeds * t).collect()
    };

    for (k, amount) in buys.iter().enumerate() {
        if *amount <= 0.0 {
            continue;
        }
        holdings[k].buy(m, *amount);
        let rupees = to_rupees(*amount);
        if rupees == 0 {
            continue;
        }
        *trades += 1;
        transactions.push(Transaction {
            index: m,
            month: label.to_string(),
            event: TransactionEvent::Buy,
            asset: Some(prepared.assets[k].name.clone()),
            amount: rupees,
            note: "to target".to_string(),
        });
    }

    (proceeds, gains)
}

// ---------------------------------------------------------------------------
// Tables
// ---------------------------------------------------------------------------

/// The months a year-end row is taken at: every twelfth month, and the last
/// month of the run if the run does not end on one.
fn year_ends(months: usize) -> Vec<usize> {
    let mut out: Vec<usize> = (11..months).step_by(12).collect();
    if out.last() != Some(&(months - 1)) {
        out.push(months - 1);
    }
    out
}

fn year_rows(
    prepared: &Prepared,
    shared: &Shared<'_>,
    value: &[f64],
    sold: &[f64],
) -> Vec<YearRow> {
    year_ends(value.len())
        .into_iter()
        .map(|m| {
            let from = (m / 12) * 12;
            let invested = shared.invested[m];
            let invested_today = shared.invested_today[m];
            let val = value[m];
            let val_today = val * shared.to_today[m];

            // Summed from the rounded monthly figures, so the table's column
            // adds up to its own total exactly.
            let mut contribution = 0_i64;
            let mut contribution_today = 0_i64;
            let mut sold_total = 0_i64;
            let mut sold_today = 0_i64;
            #[allow(clippy::needless_range_loop)]
            for i in from..=m {
                contribution += to_rupees(shared.contributions[i]);
                contribution_today += to_rupees(shared.contributions[i] * shared.to_today[i]);
                sold_total += to_rupees(sold[i]);
                sold_today += to_rupees(sold[i] * shared.to_today[i]);
            }

            // Growth is the difference between the rounded columns, not the
            // rounded difference, so a reader adding up the table's own figures
            // gets the engine's answer.
            let invested = to_rupees(invested);
            let invested_today = to_rupees(invested_today);
            let value = to_rupees(val);
            let value_today = to_rupees(val_today);

            YearRow {
                year: prepared.start.year + (m / 12) as i32,
                month: shared.month_labels[m].clone(),
                invested,
                invested_today,
                value,
                value_today,
                growth: value - invested,
                growth_today: value_today - invested_today,
                contribution,
                contribution_today,
                sold: sold_total,
                sold_today,
            }
        })
        .collect()
}

fn month_rows(shared: &Shared<'_>, value: &[f64], sold: &[f64]) -> Vec<MonthRow> {
    value
        .iter()
        .enumerate()
        .map(|(m, val)| {
            let today = shared.to_today[m];
            // As in the yearly table, growth is the difference of the rounded
            // columns so the row adds up as printed.
            let invested = to_rupees(shared.invested[m]);
            let invested_today = to_rupees(shared.invested_today[m]);
            let value = to_rupees(*val);
            let value_today = to_rupees(val * today);
            MonthRow {
                index: m as u32,
                month: shared.month_labels[m].clone(),
                contribution: to_rupees(shared.contributions[m]),
                contribution_today: to_rupees(shared.contributions[m] * today),
                sold: to_rupees(sold[m]),
                sold_today: to_rupees(sold[m] * today),
                invested,
                invested_today,
                value,
                value_today,
                growth: value - invested,
                growth_today: value_today - invested_today,
            }
        })
        .collect()
}

fn year_returns(prepared: &Prepared, monthly_returns: &[f64]) -> Vec<YearReturn> {
    let months = monthly_returns.len();
    let years = months.div_ceil(12);
    (0..years)
        .map(|y| {
            let from = y * 12;
            let to = ((y + 1) * 12).min(months);
            let nominal = monthly_returns[from..to]
                .iter()
                .fold(1.0, |acc, r| acc * (1.0 + r))
                - 1.0;
            let span = (to - from) as f64 / 12.0;
            let inflation = (1.0 + prepared.inflation).powf(span);
            YearReturn {
                year: prepared.start.year + y as i32,
                nominal,
                real: (1.0 + nominal) / inflation - 1.0,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn money_goes_where_the_portfolio_is_short() {
        // ₹60 holding against a 50/50 target, with ₹40 arriving: the second
        // asset is ₹50 short of its ₹50 target, so all of it goes there.
        let buys = steer_to_underweights(&[60.0, 0.0], &[0.5, 0.5], 40.0);
        assert!((buys[0] - 0.0).abs() < 1e-9);
        assert!((buys[1] - 40.0).abs() < 1e-9);

        // Already on target: new money is split by weight.
        let buys = steer_to_underweights(&[50.0, 50.0], &[0.5, 0.5], 40.0);
        assert!((buys[0] - 20.0).abs() < 1e-9);
        assert!((buys[1] - 20.0).abs() < 1e-9);

        // Enough to close both gaps and more: the remainder follows the target.
        let buys = steer_to_underweights(&[0.0, 0.0], &[0.75, 0.25], 100.0);
        assert!((buys[0] - 75.0).abs() < 1e-9);
        assert!((buys[1] - 25.0).abs() < 1e-9);
    }

    #[test]
    fn a_full_restore_sells_exactly_the_overweight() {
        let mut holdings = vec![Holding::default(), Holding::default()];
        holdings[0].buy(0, 70.0);
        holdings[1].buy(0, 30.0);
        let sell = full_restore(&holdings, &[0.5, 0.5], 100.0);
        assert!((sell[0] - 20.0).abs() < 1e-9);
        assert_eq!(sell[1], 0.0, "an underweight asset is never sold");
    }

    #[test]
    fn lots_realise_gains_against_what_was_paid() {
        let mut holding = Holding::default();
        holding.buy(0, 100.0);
        holding.grow(2.0); // worth ₹200, cost ₹100

        let (sold, gain) = holding.sell(12, 50.0, false);
        assert!((sold - 50.0).abs() < 1e-9);
        assert!((gain - 25.0).abs() < 1e-9, "half the slice was gain");
        assert!((holding.value() - 150.0).abs() < 1e-9);
        assert!((holding.cost() - 75.0).abs() < 1e-9);
    }

    #[test]
    fn the_long_term_rule_holds_young_lots_back() {
        let mut holding = Holding::default();
        holding.buy(0, 100.0);
        holding.buy(10, 100.0);

        // In month 12 only the first lot has turned a year old.
        assert_eq!(
            holding.sellable(11, true),
            0.0,
            "neither lot is a year old yet"
        );
        assert!((holding.sellable(12, true) - 100.0).abs() < 1e-9);
        assert!((holding.sellable(12, false) - 200.0).abs() < 1e-9);

        let (sold, _) = holding.sell(12, 200.0, true);
        assert!((sold - 100.0).abs() < 1e-9, "the young lot stays put");

        // By month 22 the second lot has aged into eligibility.
        assert!((holding.sellable(21, true) - 0.0).abs() < 1e-9);
        assert!((holding.sellable(22, true) - 100.0).abs() < 1e-9);
    }

    #[test]
    fn year_ends_cover_a_short_final_year() {
        assert_eq!(year_ends(24), vec![11, 23]);
        assert_eq!(
            year_ends(30),
            vec![11, 23, 29],
            "the stub year still gets a row"
        );
        assert_eq!(year_ends(6), vec![5]);
    }
}
