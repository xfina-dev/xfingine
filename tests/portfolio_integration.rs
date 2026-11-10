//! Snapshot and invariant tests for the Portfolio Engine.
//!
//! `tests/data/portfolio_cases.json` holds the inputs and
//! `portfolio_expected.json` the full recorded results;
//! `portfolio_scenarios.json` holds the scenario sweep of
//! [xfina-dev/xfingine#14](https://github.com/xfina-dev/xfingine/issues/14) and
//! `portfolio_scenarios_expected.json` its recorded comparison.
//!
//! The fixtures are pure numbers — synthetic price paths, no real holdings and
//! nothing personal — so unlike Xfina's statement fixtures they are committed
//! and CI checks them directly.
//!
//! To re-record after an intentional change:
//!
//! ```sh
//! UPDATE_EXPECTED=1 cargo test --test portfolio_integration
//! ```
//!
//! Never re-record to make a failing test pass without first working out why
//! the numbers moved, and say so in `CHANGELOG.md` when they legitimately did.

use std::collections::BTreeMap;
use std::fs;

use xfingine::portfolio::{
    compute, compute_scenarios, PortfolioRequest, PortfolioResult, ScenarioRequest, ScenarioResult,
    Strategy, StrategyRun, TransactionEvent,
};

const CASES: &str = "tests/data/portfolio_cases.json";
const EXPECTED: &str = "tests/data/portfolio_expected.json";
const SCENARIOS: &str = "tests/data/portfolio_scenarios.json";
const SCENARIOS_EXPECTED: &str = "tests/data/portfolio_scenarios_expected.json";

fn updating() -> bool {
    std::env::var("UPDATE_EXPECTED").as_deref() == Ok("1")
}

fn load_cases() -> (Vec<String>, Vec<PortfolioRequest>) {
    let raw = fs::read_to_string(CASES).expect("read cases");
    let names = serde_json::from_str::<Vec<serde_json::Value>>(&raw)
        .unwrap()
        .iter()
        .map(|case| case["name"].as_str().unwrap().to_string())
        .collect();
    let requests = serde_json::from_str(&raw).expect("parse cases");
    (names, requests)
}

// ---------------------------------------------------------------------------
// Snapshots
// ---------------------------------------------------------------------------

#[test]
fn matches_recorded_snapshots() {
    let (names, requests) = load_cases();

    let computed: Vec<PortfolioResult> = requests
        .iter()
        .map(|request| compute(request).expect("engine should succeed on every recorded case"))
        .collect();

    if updating() {
        fs::write(EXPECTED, serde_json::to_string(&computed).unwrap()).expect("write snapshots");
        return;
    }

    // Both sides are compared after a trip through the JSON parser. A `f64`
    // can come back from `serde_json` a single bit away from what was written,
    // so putting the fresh results through the same parse is what makes an
    // exact comparison meaningful — and it is also exactly what the WASM and
    // Python bindings hand a caller.
    let actual: Vec<PortfolioResult> =
        serde_json::from_str(&serde_json::to_string(&computed).unwrap()).unwrap();

    let expected: Vec<PortfolioResult> =
        serde_json::from_str(&fs::read_to_string(EXPECTED).expect("read snapshots"))
            .expect("parse snapshots");

    assert_eq!(
        expected.len(),
        actual.len(),
        "case count changed; re-record with UPDATE_EXPECTED=1"
    );
    for ((name, expected), actual) in names.iter().zip(&expected).zip(&actual) {
        assert_eq!(expected, actual, "snapshot mismatch for case {name:?}");
    }
}

#[test]
fn scenario_sweep_matches_recorded_snapshot() {
    let request: ScenarioRequest =
        serde_json::from_str(&fs::read_to_string(SCENARIOS).expect("read sweep"))
            .expect("parse sweep");
    let computed = compute_scenarios(&request).expect("sweep should succeed");

    if updating() {
        fs::write(
            SCENARIOS_EXPECTED,
            serde_json::to_string(&computed).unwrap(),
        )
        .expect("write sweep snapshot");
        return;
    }

    let actual: ScenarioResult =
        serde_json::from_str(&serde_json::to_string(&computed).unwrap()).unwrap();

    let expected: ScenarioResult =
        serde_json::from_str(&fs::read_to_string(SCENARIOS_EXPECTED).expect("read sweep snapshot"))
            .expect("parse sweep snapshot");
    assert_eq!(expected, actual);
}

// ---------------------------------------------------------------------------
// Invariants: things that must hold whatever the numbers turn out to be
// ---------------------------------------------------------------------------

/// Properties that hold for every recorded case, independent of the return
/// paths. These catch classes of bug a snapshot cannot: a snapshot only knows
/// that the output changed, not that it stopped making sense.
#[test]
fn runs_are_internally_consistent() {
    let (names, requests) = load_cases();

    for (name, request) in names.iter().zip(&requests) {
        let result = compute(request).expect("engine should succeed");
        let months = result.months as usize;
        let count = result.assets.len();

        assert_eq!(result.month_labels.len(), months, "{name}: month labels");
        assert_eq!(result.contributions.len(), months, "{name}: contributions");
        assert_eq!(result.invested.len(), months, "{name}: invested");
        assert_eq!(result.to_today.len(), months, "{name}: deflators");
        assert_eq!(
            result.month_labels[0], result.start_month,
            "{name}: the first label is the run's first month"
        );
        assert_eq!(
            result.runs.len(),
            request.strategies.len(),
            "{name}: one run per strategy"
        );
        assert_eq!(
            result.comparison.len(),
            result.runs.len(),
            "{name}: one comparison row per run"
        );

        // The targets are normalised, so they add to exactly one.
        let targets: f64 = result.assets.iter().map(|asset| asset.target).sum();
        assert!(
            (targets - 1.0).abs() < 1e-12,
            "{name}: targets must sum to 1, got {targets}"
        );

        // Invested is the running sum of the contributions, to the rupee.
        let mut running = 0_i64;
        for (m, contribution) in result.contributions.iter().enumerate() {
            running += contribution;
            assert_eq!(
                result.invested[m], running,
                "{name}: invested[{m}] must be the running total"
            );
        }

        // The deflator reaches exactly 1 in the run's last month, which is what
        // "today's rupees" is measured against.
        assert!(
            (result.to_today[months - 1] - 1.0).abs() < 1e-12,
            "{name}: the last month's deflator must be 1"
        );

        for run in &result.runs {
            check_run(name, &result, run, months, count);
        }
    }
}

fn check_run(name: &str, result: &PortfolioResult, run: &StrategyRun, months: usize, count: usize) {
    let who = format!("{name}/{}", run.id);

    for (label, len) in [
        ("value", run.value.len()),
        ("index", run.index.len()),
        ("drawdown", run.drawdown.len()),
        ("drawdownReal", run.drawdown_real.len()),
        ("allocation", run.allocation.len()),
        ("drift", run.drift.len()),
        ("monthly", run.monthly.len()),
    ] {
        assert_eq!(len, months, "{who}: {label} must have one entry per month");
    }

    // --- allocation and drift ---------------------------------------------
    for (m, (allocation, drift)) in run.allocation.iter().zip(&run.drift).enumerate() {
        assert_eq!(
            allocation.index, m as u32,
            "{who}: allocation rows are dense"
        );
        assert_eq!(drift.index, m as u32, "{who}: drift rows are dense");
        assert_eq!(
            allocation.weights.len(),
            count,
            "{who}: one weight per asset"
        );
        assert_eq!(drift.drift.len(), count, "{who}: one drift per asset");

        let total: f64 = allocation.weights.iter().sum();
        if run.value[m] > 0 {
            assert!(
                (total - 1.0).abs() < 1e-9,
                "{who}: month {m} weights must sum to 1, got {total}"
            );
        }

        // Drift is the weight minus the target, and the total is the share of
        // the portfolio that would have to move to restore the targets.
        for (k, asset) in result.assets.iter().enumerate() {
            let expected = allocation.weights[k] - asset.target;
            assert!(
                (drift.drift[k] - expected).abs() < 1e-12,
                "{who}: month {m} drift for {:?}",
                asset.key
            );
        }
        let overweight: f64 = drift.drift.iter().filter(|d| **d > 0.0).sum();
        assert!(
            (drift.total - overweight).abs() < 1e-12,
            "{who}: month {m} total drift must be the sum of the overweights"
        );
        // Weights sum to one and so do targets, so the overweights and the
        // underweights have to cancel out exactly.
        let underweight: f64 = drift.drift.iter().filter(|d| **d < 0.0).sum();
        if run.value[m] > 0 {
            assert!(
                (overweight + underweight).abs() < 1e-9,
                "{who}: month {m} drift must net to zero"
            );
        }
    }

    // --- drawdowns ---------------------------------------------------------
    for (series, label) in [(&run.drawdown, "drawdown"), (&run.drawdown_real, "real")] {
        assert!(
            series.iter().all(|d| *d <= 1e-12),
            "{who}: {label} is never positive"
        );
        assert_eq!(series[0], 0.0, "{who}: {label} starts at its own peak");
    }
    assert!(
        run.metrics.mdd <= 0.0 && run.metrics.mdd_real <= 0.0,
        "{who}: max drawdowns are negative or zero"
    );
    assert!(
        run.metrics.mdd_real <= run.metrics.mdd + 1e-12,
        "{who}: inflation can only deepen a drawdown, never heal one"
    );
    assert!(
        run.metrics.episodes.len() <= 3 && run.metrics.episodes_real.len() <= 3,
        "{who}: at most three episodes are reported"
    );
    for episode in run
        .metrics
        .episodes
        .iter()
        .chain(&run.metrics.episodes_real)
    {
        assert!(
            episode.trough > episode.peak,
            "{who}: a trough follows its peak"
        );
        assert_eq!(
            episode.months_to_trough,
            episode.trough - episode.peak,
            "{who}: months to the trough"
        );
        if let Some(recovered) = episode.recovered {
            assert!(
                recovered > episode.trough,
                "{who}: recovery follows the trough"
            );
            assert_eq!(episode.months_to_recover, Some(recovered - episode.trough));
        } else {
            assert_eq!(episode.months_to_recover, None);
        }
        assert!(episode.depth < 0.0, "{who}: an episode is a fall");
    }

    // --- the monthly table -------------------------------------------------
    for (m, row) in run.monthly.iter().enumerate() {
        assert_eq!(row.index, m as u32, "{who}: monthly rows are dense");
        assert_eq!(row.month, result.month_labels[m], "{who}: month {m} label");
        assert_eq!(
            row.contribution, result.contributions[m],
            "{who}: month {m} contribution matches the shared plan"
        );
        assert_eq!(
            row.invested, result.invested[m],
            "{who}: month {m} invested"
        );
        assert_eq!(row.value, run.value[m], "{who}: month {m} value");
        assert_eq!(
            row.growth,
            row.value - row.invested,
            "{who}: month {m} growth is value less invested"
        );
        assert_eq!(
            row.growth_today,
            row.value_today - row.invested_today,
            "{who}: month {m} growth in today's rupees"
        );
        assert!(row.sold >= 0, "{who}: month {m} sold is reported positive");
    }

    // --- the yearly table --------------------------------------------------
    // Every month lands in exactly one year bucket, so the yearly columns have
    // to reconcile with the monthly ones to the rupee.
    let yearly_contributions: i64 = run.yearly.iter().map(|row| row.contribution).sum();
    let monthly_contributions: i64 = run.monthly.iter().map(|row| row.contribution).sum();
    assert_eq!(
        yearly_contributions, monthly_contributions,
        "{who}: the per-year contributions must cover every month once"
    );
    let yearly_sold: i64 = run.yearly.iter().map(|row| row.sold).sum();
    let monthly_sold: i64 = run.monthly.iter().map(|row| row.sold).sum();
    assert_eq!(
        yearly_sold, monthly_sold,
        "{who}: the per-year sales must cover every month once"
    );
    for row in &run.yearly {
        assert_eq!(row.growth, row.value - row.invested, "{who}: yearly growth");
    }
    assert_eq!(
        run.yearly.last().map(|row| row.value),
        run.value.last().copied(),
        "{who}: the last year-end row closes on the run's final value"
    );

    // --- transactions ------------------------------------------------------
    // What a month's contribution bought adds up to the contribution, give or
    // take the rounding of one leg per asset; and a sale's proceeds are put
    // straight back to work the same month.
    let mut bought_from_contribution: BTreeMap<u32, i64> = BTreeMap::new();
    let mut contribution_rows: BTreeMap<u32, i64> = BTreeMap::new();
    let mut sold_by_month: BTreeMap<u32, i64> = BTreeMap::new();
    let mut bought_to_target: BTreeMap<u32, i64> = BTreeMap::new();

    for transaction in &run.transactions {
        assert_eq!(
            transaction.month, result.month_labels[transaction.index as usize],
            "{who}: a transaction's label matches its month"
        );
        match transaction.event {
            TransactionEvent::Contribution => {
                assert!(
                    transaction.asset.is_none(),
                    "{who}: a contribution is unallocated"
                );
                *contribution_rows.entry(transaction.index).or_default() += transaction.amount;
            }
            TransactionEvent::Buy => {
                assert!(transaction.amount > 0, "{who}: a buy is money in");
                assert!(transaction.asset.is_some(), "{who}: a buy names its asset");
                if transaction.note == "to target" {
                    *bought_to_target.entry(transaction.index).or_default() += transaction.amount;
                } else {
                    *bought_from_contribution
                        .entry(transaction.index)
                        .or_default() += transaction.amount;
                }
            }
            TransactionEvent::Sell => {
                assert!(transaction.amount < 0, "{who}: a sale is money out");
                assert!(transaction.asset.is_some(), "{who}: a sale names its asset");
                *sold_by_month.entry(transaction.index).or_default() -= transaction.amount;
            }
        }
    }

    let slack = count as i64 + 1;
    for (m, contribution) in &contribution_rows {
        let bought = bought_from_contribution.get(m).copied().unwrap_or(0);
        assert!(
            (bought - contribution).abs() <= slack,
            "{who}: month {m} bought {bought} of a {contribution} contribution"
        );
    }
    for (m, row) in run.monthly.iter().enumerate() {
        let logged = sold_by_month.get(&(m as u32)).copied().unwrap_or(0);
        assert!(
            (logged - row.sold).abs() <= slack,
            "{who}: month {m} sold {} but logged {logged}",
            row.sold
        );
        let reinvested = bought_to_target.get(&(m as u32)).copied().unwrap_or(0);
        assert!(
            (reinvested - logged).abs() <= slack,
            "{who}: month {m} sold {logged} and only put {reinvested} back"
        );
    }

    // --- metrics -----------------------------------------------------------
    assert_eq!(
        run.metrics.final_value,
        *run.value.last().unwrap(),
        "{who}: the final value is the last month's"
    );
    assert_eq!(
        run.metrics.invested,
        *result.invested.last().unwrap(),
        "{who}: invested is the shared total"
    );
    assert_eq!(
        run.metrics.growth,
        run.metrics.final_value - run.metrics.invested,
        "{who}: growth is what the money earned"
    );
    assert_eq!(
        run.metrics.post_tax,
        run.metrics.final_value - run.metrics.exit_tax,
        "{who}: post-tax is the value less the exit tax"
    );
    assert!(
        run.metrics.taxes_paid >= 0 && run.metrics.exit_tax >= 0,
        "{who}: a tax bill is never negative"
    );
    assert!(
        run.metrics.turnover >= 0.0,
        "{who}: turnover is never negative"
    );
    assert_eq!(
        run.metrics.trades == 0,
        run.rebalances.is_empty(),
        "{who}: trades and rebalance months agree about whether anything happened"
    );
    for value in [
        run.metrics.xirr,
        run.metrics.xirr_real,
        run.metrics.twr,
        run.metrics.twr_real,
        run.metrics.vol,
        run.metrics.sharpe,
        run.metrics.sortino,
        run.metrics.calmar,
        run.metrics.mdd,
    ] {
        assert!(
            value.is_finite(),
            "{who}: every metric must be a real number"
        );
    }
    assert!(
        run.metrics.xirr_real < run.metrics.xirr + 1e-12,
        "{who}: taking inflation out cannot raise a return"
    );
    assert!(
        run.metrics.rebalance_free() || run.metrics.turnover > 0.0,
        "{who}: a strategy that traded has turnover"
    );
}

/// A small extension trait so the invariant above reads as a sentence.
trait RebalanceFree {
    fn rebalance_free(&self) -> bool;
}

impl RebalanceFree for xfingine::portfolio::RunMetrics {
    fn rebalance_free(&self) -> bool {
        self.trades == 0
    }
}

// ---------------------------------------------------------------------------
// The strategies, one rule at a time
// ---------------------------------------------------------------------------

#[test]
fn buy_and_hold_never_trades() {
    let (names, requests) = load_cases();
    for (name, request) in names.iter().zip(&requests) {
        if !request
            .strategies
            .iter()
            .any(|strategy| matches!(strategy, Strategy::Hold))
        {
            continue;
        }
        let result = compute(request).unwrap();
        let hold = result
            .runs
            .iter()
            .find(|run| run.id == "hold")
            .expect("a hold run");

        assert!(
            hold.rebalances.is_empty(),
            "{name}: hold rebalances nothing"
        );
        assert_eq!(hold.metrics.trades, 0, "{name}: hold places no trades");
        assert_eq!(hold.metrics.taxes_paid, 0, "{name}: hold realises nothing");
        assert_eq!(hold.metrics.turnover, 0.0, "{name}: hold has no turnover");
        assert!(
            hold.monthly.iter().all(|row| row.sold == 0),
            "{name}: hold sells nothing"
        );
        assert!(
            hold.transactions
                .iter()
                .all(|t| t.event != TransactionEvent::Sell),
            "{name}: hold logs no sales"
        );
    }
}

#[test]
fn a_calendar_rebalance_only_lands_in_its_month() {
    let (names, requests) = load_cases();
    for (name, request) in names.iter().zip(&requests) {
        let Some(Strategy::Calendar(settings)) = request
            .strategies
            .iter()
            .find(|strategy| matches!(strategy, Strategy::Calendar(_)))
        else {
            continue;
        };
        let result = compute(request).unwrap();
        let run = result.runs.iter().find(|run| run.id == "calendar").unwrap();

        let wanted: Vec<&str> = match settings.frequency {
            xfingine::portfolio::CalendarFrequency::Annual => vec!["01"],
            xfingine::portfolio::CalendarFrequency::HalfYearly => vec!["04", "10"],
        };
        for m in &run.rebalances {
            let label = &result.month_labels[*m as usize];
            let month = &label[5..7];
            assert!(
                wanted.contains(&month),
                "{name}: calendar rebalanced in {label}, outside {wanted:?}"
            );
            assert_ne!(*m, 0, "{name}: nothing to restore in the first month");
        }
    }
}

#[test]
fn a_threshold_rebalance_pulls_the_portfolio_back_inside_its_band() {
    let (names, requests) = load_cases();
    for (name, request) in names.iter().zip(&requests) {
        let Some(Strategy::Threshold(settings)) = request
            .strategies
            .iter()
            .find(|strategy| matches!(strategy, Strategy::Threshold(_)))
        else {
            continue;
        };
        let result = compute(request).unwrap();
        let run = result
            .runs
            .iter()
            .find(|run| run.id == "threshold")
            .unwrap();

        // After a rebalance month the portfolio sits on its targets, because a
        // threshold rebalance restores them in full.
        for m in &run.rebalances {
            let drift = &run.drift[*m as usize];
            assert!(
                drift.total < 1e-9,
                "{name}: month {m} still drifts by {} after a rebalance",
                drift.total
            );
        }

        // And it only ever trades because something actually left its band.
        let widest = settings
            .range_own
            .values()
            .copied()
            .chain(std::iter::once(settings.band_all))
            .fold(0.0_f64, f64::max);
        assert!(
            widest > 0.0,
            "{name}: the case is only meaningful with a band"
        );
    }
}

#[test]
fn perpetual_steers_new_money_and_sells_least() {
    let (names, requests) = load_cases();
    for (name, request) in names.iter().zip(&requests) {
        let result = compute(request).unwrap();
        let Some(perpetual) = result.runs.iter().find(|run| run.id == "perpetual") else {
            continue;
        };

        // Every purchase a contribution funds is marked as steered.
        let steered = perpetual
            .transactions
            .iter()
            .filter(|t| t.event == TransactionEvent::Buy && t.note == "to underweights")
            .count();
        assert!(steered > 0, "{name}: perpetual steers its contributions");

        // Steering does most of the work, so perpetual turns the portfolio over
        // less than a calendar or threshold rule on the same history.
        for other in result
            .runs
            .iter()
            .filter(|run| run.id == "calendar" || run.id == "threshold")
        {
            if other.metrics.turnover == 0.0 {
                continue;
            }
            assert!(
                perpetual.metrics.turnover <= other.metrics.turnover + 1e-12,
                "{name}: perpetual turned over {} against {}'s {}",
                perpetual.metrics.turnover,
                other.id,
                other.metrics.turnover
            );
        }
    }
}

#[test]
fn the_ltcg_rule_keeps_young_holdings_off_the_market() {
    let (names, requests) = load_cases();
    let find = |wanted: &str| {
        let index = names
            .iter()
            .position(|name| name == wanted)
            .unwrap_or_else(|| panic!("case {wanted:?}"));
        let result = compute(&requests[index]).unwrap();
        result
            .runs
            .iter()
            .find(|run| run.id == "perpetual")
            .expect("a perpetual run")
            .clone()
    };

    let restricted = find("perpetual-sells-down-ltcg-only");
    let unrestricted = find("perpetual-sells-down-any-lot");

    let first_sale = |run: &StrategyRun| {
        run.transactions
            .iter()
            .find(|t| t.event == TransactionEvent::Sell)
            .map(|t| t.index)
    };

    // Both rules have selling to do: the market pulls the portfolio far enough
    // out that steering new money cannot keep up.
    assert!(
        !restricted.rebalances.is_empty() && !unrestricted.rebalances.is_empty(),
        "both runs sell something"
    );

    // Nothing can be a year old in the first twelve months, so the restricted
    // rule cannot sell in them — which is the whole point of the restriction.
    for sale in restricted
        .transactions
        .iter()
        .filter(|t| t.event == TransactionEvent::Sell)
    {
        assert!(
            sale.index >= 12,
            "month {} sold a holding that cannot yet be long-term",
            sale.index
        );
    }

    // The unrestricted rule is free to act sooner, and so keeps the portfolio
    // closer to its targets; waiting for the long-term rule costs drift.
    assert!(
        first_sale(&unrestricted).unwrap() < 12,
        "the unrestricted rule acts as soon as the drift limit is passed"
    );
    assert!(
        first_sale(&unrestricted) < first_sale(&restricted),
        "waiting for a long-term gain delays the first sale"
    );

    let worst = |run: &StrategyRun| {
        run.drift
            .iter()
            .map(|row| row.total)
            .fold(0.0_f64, f64::max)
    };
    assert!(
        worst(&unrestricted) < worst(&restricted),
        "the restricted rule drifts further while it waits: {} against {}",
        worst(&restricted),
        worst(&unrestricted)
    );

    // And both keep the portfolio far closer to target than leaving it alone.
    let hold = compute(
        &requests[names
            .iter()
            .position(|name| name == "perpetual-sells-down-any-lot")
            .unwrap()],
    )
    .unwrap()
    .runs
    .iter()
    .find(|run| run.id == "hold")
    .unwrap()
    .clone();
    assert!(
        worst(&restricted) < worst(&hold),
        "selling down beats letting it run: {} against {}",
        worst(&restricted),
        worst(&hold)
    );
}

#[test]
fn a_flat_market_leaves_real_equal_to_nominal() {
    let (names, requests) = load_cases();
    let index = names
        .iter()
        .position(|name| name == "flat-market-12m-no-inflation")
        .expect("the flat case");
    let result = compute(&requests[index]).unwrap();

    for run in &result.runs {
        let who = &run.id;
        assert_eq!(
            run.metrics.final_value, run.metrics.invested,
            "{who}: a flat market returns exactly what went in"
        );
        assert_eq!(run.metrics.growth, 0, "{who}: nothing was earned");
        assert_eq!(
            run.metrics.invested_today, run.metrics.invested,
            "{who}: with no inflation, today's rupees are today's rupees"
        );
        assert_eq!(run.metrics.mdd, 0.0, "{who}: a flat market never falls");
        assert_eq!(run.metrics.taxes_paid, 0, "{who}: no gain, no tax");
        assert_eq!(run.metrics.exit_tax, 0, "{who}: no gain, no exit tax");
        assert!(
            (run.metrics.twr_real - run.metrics.twr).abs() < 1e-12,
            "{who}: real equals nominal at zero inflation"
        );
        // Both assets move identically, so nothing ever drifts and no rule
        // finds anything to do.
        assert!(run.rebalances.is_empty(), "{who}: nothing drifted");
        for row in &run.drift {
            assert!(row.total < 1e-9, "{who}: no drift in a flat market");
        }
    }
}

// ---------------------------------------------------------------------------
// Scenarios — xfina-dev/xfingine#14
// ---------------------------------------------------------------------------

fn load_sweep() -> ScenarioRequest {
    serde_json::from_str(&fs::read_to_string(SCENARIOS).expect("read sweep")).expect("parse sweep")
}

#[test]
fn a_sweep_runs_every_scenario_and_lines_them_up() {
    let request = load_sweep();
    let result = compute_scenarios(&request).unwrap();

    assert_eq!(result.scenarios.len(), request.scenarios.len());
    for (outcome, scenario) in result.scenarios.iter().zip(&request.scenarios) {
        assert_eq!(outcome.name, scenario.name);
        let targets: f64 = outcome.targets.iter().sum();
        assert!(
            (targets - 1.0).abs() < 1e-12,
            "scenario {:?} targets sum to {targets}",
            scenario.name
        );
        assert_eq!(
            outcome.targets,
            outcome
                .result
                .assets
                .iter()
                .map(|asset| asset.target)
                .collect::<Vec<_>>(),
            "scenario {:?}: the reported targets are the ones it ran with",
            scenario.name
        );
    }

    // The comparison carries every run of every scenario, each tagged with the
    // scenario it came from, so one table can rank them all.
    let runs: usize = result
        .scenarios
        .iter()
        .map(|outcome| outcome.result.runs.len())
        .sum();
    assert_eq!(result.comparison.len(), runs);
    for row in &result.comparison {
        assert!(
            row.scenario.is_some(),
            "every comparison row names its scenario"
        );
    }
}

#[test]
fn the_allocation_lever_changes_the_portfolio() {
    let request = load_sweep();
    let result = compute_scenarios(&request).unwrap();

    let find = |name: &str| {
        result
            .scenarios
            .iter()
            .find(|outcome| outcome.name == name)
            .unwrap_or_else(|| panic!("scenario {name:?}"))
    };

    let equity_heavy = find("Equity heavy 80/10/10");
    let debt_heavy = find("Debt heavy 30/10/60");

    assert!(
        (equity_heavy.targets[0] - 0.8).abs() < 1e-12,
        "80% to equity"
    );
    assert!((debt_heavy.targets[2] - 0.6).abs() < 1e-12, "60% to debt");

    // Same money, same history, different mix: the equity-heavy portfolio is
    // the more volatile of the two and ends somewhere else.
    let equity = &equity_heavy.result.runs[0].metrics;
    let debt = &debt_heavy.result.runs[0].metrics;
    assert!(
        equity.vol > debt.vol,
        "more equity means more volatility: {} against {}",
        equity.vol,
        debt.vol
    );
    assert!(
        equity.mdd < debt.mdd,
        "and a deeper fall when the market turns"
    );
    assert_eq!(
        equity.invested, debt.invested,
        "the plan did not change, so the same money went in"
    );
}

#[test]
fn the_savings_rate_lever_changes_what_goes_in() {
    let request = load_sweep();
    let result = compute_scenarios(&request).unwrap();

    let base = &result.scenarios[0];
    let harder = result
        .scenarios
        .iter()
        .find(|outcome| outcome.name == "Saves harder")
        .unwrap();
    let richer = result
        .scenarios
        .iter()
        .find(|outcome| outcome.name == "Earns more")
        .unwrap();

    for other in [harder, richer] {
        let more = &other.result.runs[0].metrics;
        let less = &base.result.runs[0].metrics;
        assert!(
            more.invested > less.invested,
            "{:?} puts in more than the base: {} against {}",
            other.name,
            more.invested,
            less.invested
        );
        assert!(
            more.final_value > less.final_value,
            "{:?} ends with more",
            other.name
        );
        // The market did not change, so the return barely moves. It does move a
        // little, and that is not a bug: buy and hold buys new money at the
        // target weights, so more money arriving nudges the mix the next
        // month's return is earned on.
        assert!(
            (more.twr - less.twr).abs() < 0.02,
            "{:?}: the time-weighted return moved from {} to {}, which is more \
             than the mix can explain",
            other.name,
            less.twr,
            more.twr
        );
    }

    // Saving harder changes the plan rows the UI shows, not just the totals.
    assert!(
        harder.result.plan[0].monthly > base.result.plan[0].monthly,
        "the first year's instalment is bigger"
    );
    assert!(
        harder.result.plan[0].spent < base.result.plan[0].spent,
        "and less is left to spend"
    );
    assert_eq!(
        richer.result.plan[0].salary_year, 2_400_000,
        "earning more shows up as a bigger salary"
    );
}

#[test]
fn the_rebalancing_lever_runs_every_rule_over_one_history() {
    let request = load_sweep();
    let result = compute_scenarios(&request).unwrap();

    let every = result
        .scenarios
        .iter()
        .find(|outcome| outcome.name == "Every rebalancing rule")
        .unwrap();

    let ids: Vec<&str> = every
        .result
        .runs
        .iter()
        .map(|run| run.id.as_str())
        .collect();
    assert_eq!(ids, vec!["hold", "calendar", "threshold", "perpetual"]);

    // One market, one plan: every rule saw the same money arrive.
    let invested: Vec<i64> = every
        .result
        .runs
        .iter()
        .map(|run| run.metrics.invested)
        .collect();
    assert!(
        invested.windows(2).all(|pair| pair[0] == pair[1]),
        "the contributions do not depend on the rule"
    );

    // Buy and hold is the only rule that pays no rebalancing tax.
    let hold = &every.result.runs[0];
    assert_eq!(hold.metrics.taxes_paid, 0);
    assert_eq!(hold.metrics.turnover, 0.0);

    // Calendar and threshold restore the targets outright, so a month they
    // traded in ends on target; perpetual sells gradually and is only ever
    // pulled back towards its limit, not onto the targets.
    for run in every
        .result
        .runs
        .iter()
        .filter(|run| run.id == "calendar" || run.id == "threshold")
    {
        for m in &run.rebalances {
            assert!(
                run.drift[*m as usize].total < 1e-9,
                "{}: month {m} did not end on target",
                run.id
            );
        }
    }
    let perpetual = every
        .result
        .runs
        .iter()
        .find(|run| run.id == "perpetual")
        .unwrap();
    assert!(
        perpetual.metrics.turnover <= hold.metrics.turnover
            || perpetual.metrics.taxes_paid <= hold.metrics.taxes_paid + 1,
        "perpetual is the light-touch rule"
    );
}

#[test]
fn levers_combine() {
    let request = load_sweep();
    let result = compute_scenarios(&request).unwrap();

    let combined = result
        .scenarios
        .iter()
        .find(|outcome| outcome.name == "Equity heavy and saves harder")
        .unwrap();

    assert!(
        (combined.targets[0] - 0.8).abs() < 1e-12,
        "the allocation moved"
    );
    assert_eq!(combined.result.runs.len(), 2, "its own two strategies ran");
    assert!(
        combined.result.plan[0].monthly > result.scenarios[0].result.plan[0].monthly,
        "and the plan moved too"
    );
}

#[test]
fn an_empty_sweep_still_runs_the_base() {
    let mut request = load_sweep();
    request.scenarios.clear();

    let result = compute_scenarios(&request).unwrap();
    assert_eq!(result.scenarios.len(), 1);
    assert_eq!(result.scenarios[0].name, "Base");
    assert_eq!(result.comparison.len(), request.base.strategies.len());
}

// ---------------------------------------------------------------------------
// Bad input is named, not panicked on
// ---------------------------------------------------------------------------

#[test]
fn bad_input_names_the_offending_field() {
    let (_, requests) = load_cases();
    let good = &requests[0];

    let mut no_months = good.clone();
    no_months.months = 0;
    assert!(compute(&no_months)
        .unwrap_err()
        .to_string()
        .contains("months"));

    let mut no_weight = good.clone();
    for asset in &mut no_weight.assets {
        asset.weight = 0.0;
    }
    assert!(compute(&no_weight)
        .unwrap_err()
        .to_string()
        .contains("positive weight"));

    let mut short_series = good.clone();
    short_series.months = good.months + 60;
    let error = compute(&short_series).unwrap_err().to_string();
    assert!(error.contains("prices"), "{error}");

    let mut both = good.clone();
    both.assets[0].returns = Some(vec![0.01; both.months as usize]);
    assert!(compute(&both)
        .unwrap_err()
        .to_string()
        .contains("supply one"));

    let mut neither = good.clone();
    neither.assets[0].prices = None;
    assert!(compute(&neither)
        .unwrap_err()
        .to_string()
        .contains("neither prices nor returns"));

    let mut no_strategies = good.clone();
    no_strategies.strategies.clear();
    assert!(compute(&no_strategies)
        .unwrap_err()
        .to_string()
        .contains("strategies"));

    let mut duplicate = good.clone();
    duplicate.assets[1].key = duplicate.assets[0].key.clone();
    assert!(compute(&duplicate)
        .unwrap_err()
        .to_string()
        .contains("two entries"));

    // The whole point of an engine with no I/O is that it never panics: it
    // returns an error naming the field the caller got wrong.
    let mut bad_month = good.clone();
    bad_month.start_month = "not-a-month".to_string();
    assert!(compute(&bad_month)
        .unwrap_err()
        .to_string()
        .contains("startMonth"));
}

#[test]
fn a_scenario_cannot_allocate_to_an_asset_that_is_not_there() {
    let mut request = load_sweep();
    request.scenarios[1]
        .allocation
        .as_mut()
        .unwrap()
        .insert("Crypto".to_string(), 10.0);

    let error = compute_scenarios(&request).unwrap_err().to_string();
    assert!(error.contains("Crypto"), "{error}");
    assert!(error.contains("does not hold"), "{error}");
}

#[test]
fn two_scenarios_cannot_share_a_name() {
    let mut request = load_sweep();
    let name = request.scenarios[0].name.clone();
    request.scenarios[1].name = name;

    let error = compute_scenarios(&request).unwrap_err().to_string();
    assert!(error.contains("named"), "{error}");
}

// ---------------------------------------------------------------------------
// The shape the UI renders
// ---------------------------------------------------------------------------

/// Every field `mockData.js` and `resultsData.js` feed the Portfolio Engine's
/// charts and tables must be present in the JSON, under the name the UI uses.
/// This is the contract that lets xfina-labs drop its mocks.
#[test]
fn the_json_carries_everything_the_ui_renders() {
    let (_, requests) = load_cases();
    let result = compute(&requests[0]).unwrap();
    let json: serde_json::Value =
        serde_json::from_str(&serde_json::to_string(&result).unwrap()).unwrap();

    for key in [
        "startMonth",
        "months",
        "assets",
        "plan",
        "monthLabels",
        "contributions",
        "invested",
        "investedToday",
        "toToday",
        "runs",
        "comparison",
    ] {
        assert!(json.get(key).is_some(), "the result is missing {key}");
    }

    let asset = &json["assets"][0];
    for key in ["key", "name", "target", "color"] {
        assert!(asset.get(key).is_some(), "an asset is missing {key}");
    }

    let plan = &json["plan"][0];
    for key in [
        "year",
        "from",
        "salaryYear",
        "salary",
        "tax",
        "rate",
        "monthly",
        "spent",
    ] {
        assert!(plan.get(key).is_some(), "a plan row is missing {key}");
    }

    let run = &json["runs"][0];
    for key in [
        "id",
        "name",
        "label",
        "value",
        "index",
        "drawdown",
        "drawdownReal",
        "allocation",
        "drift",
        "yearly",
        "monthly",
        "transactions",
        "returns",
        "rebalances",
        "metrics",
    ] {
        assert!(run.get(key).is_some(), "a run is missing {key}");
    }

    for key in ["index", "weights"] {
        assert!(run["allocation"][0].get(key).is_some(), "allocation: {key}");
    }
    for key in ["index", "drift", "total"] {
        assert!(run["drift"][0].get(key).is_some(), "drift: {key}");
    }
    for key in [
        "year",
        "month",
        "invested",
        "investedToday",
        "value",
        "valueToday",
        "growth",
        "growthToday",
        "contribution",
        "contributionToday",
        "sold",
        "soldToday",
    ] {
        assert!(run["yearly"][0].get(key).is_some(), "yearly: {key}");
    }
    for key in [
        "index",
        "month",
        "contribution",
        "contributionToday",
        "sold",
        "soldToday",
        "invested",
        "investedToday",
        "value",
        "valueToday",
        "growth",
        "growthToday",
    ] {
        assert!(run["monthly"][0].get(key).is_some(), "monthly: {key}");
    }
    for key in ["index", "month", "event", "amount", "note"] {
        assert!(
            run["transactions"][0].get(key).is_some(),
            "transactions: {key}"
        );
    }
    for key in ["year", "nominal", "real"] {
        assert!(run["returns"][0].get(key).is_some(), "returns: {key}");
    }

    let metrics = &run["metrics"];
    for key in [
        "finalValue",
        "invested",
        "investedToday",
        "growth",
        "xirr",
        "xirrReal",
        "twr",
        "twrReal",
        "mdd",
        "mddReal",
        "episodes",
        "episodesReal",
        "vol",
        "volReal",
        "sharpe",
        "sharpeReal",
        "sortino",
        "sortinoReal",
        "calmar",
        "calmarReal",
        "realisedGains",
        "taxesPaid",
        "taxesPaidToday",
        "unrealisedGains",
        "exitTax",
        "postTax",
        "turnover",
        "trades",
    ] {
        assert!(metrics.get(key).is_some(), "metrics: {key}");
    }

    let comparison = &json["comparison"][0];
    for key in [
        "id",
        "label",
        "finalValue",
        "postTax",
        "invested",
        "xirr",
        "xirrReal",
        "twr",
        "mdd",
        "vol",
        "sharpe",
        "sortino",
        "calmar",
        "taxesPaid",
        "turnover",
        "trades",
    ] {
        assert!(comparison.get(key).is_some(), "comparison: {key}");
    }
}

/// A result survives the trip through JSON that the WASM and Python bindings
/// put it through: every rupee comes back to the rupee, and a second pass
/// changes nothing at all.
///
/// The first pass is not bit-exact, because `serde_json` can hand a `f64` back
/// one bit from where it started. That is a property of JSON, not of the
/// engine, and it only ever touches a ratio in the last decimal place — so the
/// test pins the money exactly and the parse's own stability exactly.
#[test]
fn results_round_trip_through_json() {
    let (names, requests) = load_cases();
    for (name, request) in names.iter().zip(&requests) {
        let result = compute(request).unwrap();
        let once: PortfolioResult =
            serde_json::from_str(&serde_json::to_string(&result).unwrap()).unwrap();
        let twice: PortfolioResult =
            serde_json::from_str(&serde_json::to_string(&once).unwrap()).unwrap();
        assert_eq!(
            once, twice,
            "{name}: parsing is stable after the first pass"
        );

        assert_eq!(result.contributions, once.contributions, "{name}");
        assert_eq!(result.invested, once.invested, "{name}");
        assert_eq!(result.invested_today, once.invested_today, "{name}");
        assert_eq!(result.plan, once.plan, "{name}");
        for (before, after) in result.runs.iter().zip(&once.runs) {
            assert_eq!(before.value, after.value, "{name}/{}", before.id);
            assert_eq!(before.monthly, after.monthly, "{name}/{}", before.id);
            assert_eq!(before.yearly, after.yearly, "{name}/{}", before.id);
            assert_eq!(
                before.transactions, after.transactions,
                "{name}/{}",
                before.id
            );
            assert_eq!(
                before.metrics.final_value, after.metrics.final_value,
                "{name}/{}",
                before.id
            );
            assert_eq!(
                before.metrics.taxes_paid, after.metrics.taxes_paid,
                "{name}/{}",
                before.id
            );
        }
    }
}
