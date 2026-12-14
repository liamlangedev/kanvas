//! FSRS-6, exakt nach `py-fsrs` 6.3.2 (`fsrs/scheduler.py`).
//!
//! Die Konfiguration: **beide Schrittlisten leer**, kein Fuzzing,
//! `desired_retention = 0.9`. Damit faellt der gesamte Learning-/
//! Relearning-Zustandsautomat weg: `scheduler.py:309-313` springt bei leerer
//! `learning_steps` sofort nach `Review`, und `Again` nimmt im Review-Zustand
//! `scheduler.py:393-397` den Zweig **ohne** Relearning. Diese Datei bildet
//! deshalb genau einen Zustand ab: `Review`.
//!
//! Belegstellen (py-fsrs 6.3.2, `fsrs/scheduler.py`):
//! - `:187-188` DECAY/FACTOR, `:56-57` STABILITY_MIN, `:106-107` Difficulty-Grenzen
//! - `:222-234` Retrievability, `:662-677` Initialwerte
//! - `:679-695` Intervall, `:697-714` Kurzzeit-Stability
//! - `:716-734` Difficulty, `:766-783` Forget-Stability, `:785-804` Recall-Stability
//!
//! Kein Zufall: Fuzzing ist abgeschaltet, wie in `py-fsrs`.

use chrono::NaiveDate;

/// Gewichte des FSRS-6-Modells (21 Stueck), unveraendert die Vorgabe von
/// `py-fsrs` 6.3.2. Abweichung = andere Intervalle.
pub const DEFAULT_W: [f64; 21] = [
    0.212, 1.2931, 2.3065, 8.2956, 6.4133, 0.8334, 3.0194, 0.001, 1.8722, 0.1666, 0.796, 1.4835,
    0.0614, 0.2629, 1.6483, 0.6014, 1.8729, 0.5425, 0.0912, 0.0658, 0.1542,
];

/// Untergrenze der Stability (`scheduler.py:56`).
const STABILITY_MIN: f64 = 0.001;
/// Grenzen der Difficulty (`scheduler.py:106-107`).
const MIN_DIFFICULTY: f64 = 1.0;
const MAX_DIFFICULTY: f64 = 10.0;
/// Obergrenze des Intervalls in Tagen (`scheduler.py:175`, Vorgabe 36500).
const MAXIMUM_INTERVAL: f64 = 36500.0;

/// Die vier Bewertungen (`K2-Grades`).
///
/// Die Zahlenwerte sind Vertragsbestandteil: sie stehen so auch in
/// `history.result` (`1` wieder, `2` knapp, `3` gut, `4` leicht).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rating {
    Again = 1,
    Hard = 2,
    Good = 3,
    Easy = 4,
}

impl Rating {
    /// Grade 1-4. `0` (Alt-Historie) und alles
    /// ausserhalb 1-4 ist ein Fehler, kein stiller Default.
    pub fn from_grade(grade: i64) -> Result<Rating, FsrsError> {
        match grade {
            1 => Ok(Rating::Again),
            2 => Ok(Rating::Hard),
            3 => Ok(Rating::Good),
            4 => Ok(Rating::Easy),
            0 => Ok(Rating::Again),
            other => Err(FsrsError::Grade(other)),
        }
    }

    /// Der Zahlenwert, wie er in `history.result` landet.
    pub fn grade(self) -> i64 {
        self as i64
    }

    /// Erfolg = alles ausser `Again`.
    pub fn ok(self) -> bool {
        self != Rating::Again
    }

    fn index(self) -> usize {
        (self as usize) - 1
    }
}

/// Rechenfehler, die nicht aus Daten stammen.
#[derive(Debug, Clone, PartialEq)]
pub enum FsrsError {
    /// Bewertung ausserhalb 1-4.
    Grade(i64),
}

impl std::fmt::Display for FsrsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FsrsError::Grade(g) => write!(f, "Bewertung {g} ist kein Grade 1-4"),
        }
    }
}

impl std::error::Error for FsrsError {}

/// Der FSRS-Zustand einer Karte, wie er in `schedule` steht.
///
/// `stability`/`difficulty` sind `None` bei einer neuen Karte (dann greifen
/// die Initialwerte, `scheduler.py:278-282`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CardState {
    pub stability: Option<f64>,
    pub difficulty: Option<f64>,
    /// ISO-Datum `YYYY-MM-DD` der letzten Bewertung; `None` = noch nie.
    pub last_review: Option<NaiveDate>,
}

/// Ergebnis einer Bewertung: der neue DSR-Zustand plus Intervall.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ReviewOut {
    pub stability: f64,
    pub difficulty: f64,
    /// Tage bis zur naechsten Faelligkeit, mindestens 1 (`scheduler.py:690`).
    pub interval_days: i64,
    /// Faelligkeitsdatum (`today + interval_days`).
    pub due: NaiveDate,
}

/// Kaufmaennisches Runden ist **falsch**: gerundet wird half-to-even
/// (banker's rounding). Ohne das weichen Intervalle an den Halbgrenzen ab
/// (`scheduler.py:687`).
fn round_ties_even(value: f64) -> f64 {
    value.round_ties_even()
}

fn clamp_stability(stability: f64) -> f64 {
    if stability.is_nan() {
        return STABILITY_MIN;
    }
    stability.max(STABILITY_MIN)
}

fn clamp_difficulty(difficulty: f64) -> f64 {
    if difficulty.is_nan() {
        return MIN_DIFFICULTY;
    }
    difficulty.clamp(MIN_DIFFICULTY, MAX_DIFFICULTY)
}

fn decay(w: &[f64; 21]) -> f64 {
    -w[20]
}

/// `FACTOR = 0.9 ** (1 / DECAY) - 1` (`scheduler.py:188`).
///
/// Die `0.9` ist die gewuenschte Behaltensrate `desired_retention`.
fn factor(desired_retention: f64, decay: f64) -> f64 {
    desired_retention.powf(1.0 / decay) - 1.0
}

/// `(1 + FACTOR * elapsed / stability) ** DECAY` (`scheduler.py:222-234`).
///
/// Eine neue Karte hat keine Retrievability — dann gilt `0` (`:226-227`),
/// was im Recall-Zweig den Faktor `e^w[10] - 1` ergibt.
fn retrievability(
    stability: f64,
    last_review: Option<NaiveDate>,
    today: NaiveDate,
    factor: f64,
    decay: f64,
) -> f64 {
    let Some(last) = last_review else {
        return 0.0;
    };
    let elapsed = elapsed_days(last, today);
    (1.0 + factor * elapsed / stability).powf(decay)
}

/// Ganze Tage seit der letzten Bewertung, nie negativ (`scheduler.py:233`).
fn elapsed_days(last: NaiveDate, today: NaiveDate) -> f64 {
    let days = (today - last).num_days();
    if days < 0 {
        0.0
    } else {
        days as f64
    }
}

/// `w[rating-1]`, geklemmt (`scheduler.py:662-667`).
fn initial_stability(rating: Rating, w: &[f64; 21]) -> f64 {
    clamp_stability(w[rating.index()])
}

/// `w[4] - e^(w[5] * (rating - 1)) + 1`, geklemmt (`scheduler.py:669-677`).
fn initial_difficulty(rating: Rating, w: &[f64; 21], clamp: bool) -> f64 {
    let raw = w[4] - (w[5] * (rating as i32 as f64 - 1.0)).exp() + 1.0;
    if clamp {
        clamp_difficulty(raw)
    } else {
        raw
    }
}

/// `(stability / FACTOR) * (desired_retention^(1/DECAY) - 1)`, gerundet und
/// geklemmt (`scheduler.py:679-695`).
fn next_interval(stability: f64, desired_retention: f64, decay: f64, factor: f64) -> i64 {
    let raw = (stability / factor) * (desired_retention.powf(1.0 / decay) - 1.0);
    if !raw.is_finite() {
        return 1;
    }
    let rounded = round_ties_even(raw);
    if rounded < 1.0 {
        return 1;
    }
    if rounded > MAXIMUM_INTERVAL {
        return MAXIMUM_INTERVAL as i64;
    }
    rounded as i64
}

/// `e^(w[17] * (rating - 3 + w[18])) * stability^-w[19]`, bei Erfolg auf
/// `>= 1.0` geklemmt (`scheduler.py:697-714`).
fn short_term_stability(stability: f64, rating: Rating, w: &[f64; 21]) -> f64 {
    let mut increase = (w[17] * (rating as i32 as f64 - 3.0 + w[18])).exp() * stability.powf(-w[19]);
    if rating.ok() && increase < 1.0 {
        increase = 1.0;
    }
    clamp_stability(stability * increase)
}

/// Mean Reversion plus linear damping (`scheduler.py:716-734`).
fn next_difficulty(difficulty: f64, rating: Rating, w: &[f64; 21]) -> f64 {
    let arg1 = initial_difficulty(Rating::Easy, w, false);
    let delta = -(w[6] * (rating as i32 as f64 - 3.0));
    let damped = difficulty + (10.0 - difficulty) * delta / 9.0;
    let reverted = w[7] * arg1 + (1.0 - w[7]) * damped;
    clamp_difficulty(reverted)
}

/// `Again`: `min(Langzeit-Zweig, Kurzzeit-Zweig)` (`scheduler.py:766-783`).
fn forget_stability(difficulty: f64, stability: f64, retrievability: f64, w: &[f64; 21]) -> f64 {
    let long_term = w[11]
        * difficulty.powf(-w[12])
        * ((stability + 1.0).powf(w[13]) - 1.0)
        * ((1.0 - retrievability) * w[14]).exp();
    let short_term = stability / (w[17] * w[18]).exp();
    clamp_stability(long_term.min(short_term))
}

/// Hard/Good/Easy (`scheduler.py:785-804`).
fn recall_stability(
    difficulty: f64,
    stability: f64,
    retrievability: f64,
    rating: Rating,
    w: &[f64; 21],
) -> f64 {
    let hard_penalty = if rating == Rating::Hard { w[15] } else { 1.0 };
    let easy_bonus = if rating == Rating::Easy { w[16] } else { 1.0 };
    let next = stability
        * (1.0
            + w[8].exp()
                * (11.0 - difficulty)
                * stability.powf(-w[9])
                * (((1.0 - retrievability) * w[10]).exp() - 1.0)
                * hard_penalty
                * easy_bonus);
    clamp_stability(next)
}

/// Eine Bewertung anwenden — genau der Review-Zustand aus
/// `scheduler.py:365-412`.
///
/// Neue Karte (`stability`/`difficulty` `None`): die Initialwerte greifen,
/// wie in `scheduler.py:278-282`. Ist `last_review` heute oder spaeter
/// (`days_since_last_review < 1`), gilt der Kurzzeit-Zweig
/// (`scheduler.py:370-373`) — im Betrieb der Normalfall, wenn mehrmals am
/// selben Tag bewertet wird.
pub fn review(
    state: CardState,
    rating: Rating,
    today: NaiveDate,
    w: &[f64; 21],
    desired_retention: f64,
) -> ReviewOut {
    let d = decay(w);
    let factor = factor(desired_retention, d);

    let (stability, difficulty) = match (state.stability, state.difficulty) {
        (None, _) | (_, None) => {
            // Neue Karte: FSRS-Initiale (`scheduler.py:278-282`).
            (
                initial_stability(rating, w),
                initial_difficulty(rating, w, true),
            )
        }
        (Some(stability), Some(difficulty)) => {
            let same_day = match state.last_review {
                Some(last) => elapsed_days(last, today) < 1.0,
                None => false,
            };
            let new_stability = if same_day {
                short_term_stability(stability, rating, w)
            } else {
                let r = retrievability(stability, state.last_review, today, factor, d);
                match rating {
                    Rating::Again => forget_stability(difficulty, stability, r, w),
                    _ => recall_stability(difficulty, stability, r, rating, w),
                }
            };
            (new_stability, next_difficulty(difficulty, rating, w))
        }
    };

    let interval_days = next_interval(stability, desired_retention, d, factor);
    ReviewOut {
        stability,
        difficulty,
        interval_days,
        due: today + chrono::Duration::days(interval_days),
    }
}

/// Bequemer Aufruf mit den Vorgabewerten (21 Gewichte,
/// `desired_retention = 0.9`).
pub fn review_default(state: CardState, rating: Rating, today: NaiveDate) -> ReviewOut {
    review(state, rating, today, &DEFAULT_W, 0.9)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }

    /// Toleranz der Referenzvergleiche gegen `py-fsrs`.
    const EPS: f64 = 1e-6;

    fn assert_near(actual: f64, expected: f64, what: &str) {
        assert!(
            (actual - expected).abs() < EPS,
            "{what}: erwartet {expected}, bekommen {actual}"
        );
    }

    /// Eine frische Karte, eine Bewertung — Sollwerte aus der Referenz.
    #[test]
    fn neue_karte_eine_bewertung() {
        let day = d(2026, 9, 20);
        let cases = [
            (Rating::Again, 0.212, 6.4133, "2026-09-21", 1),
            (Rating::Hard, 1.2931, 5.112171, "2026-09-21", 1),
            (Rating::Good, 2.3065, 2.118104, "2026-09-22", 2),
            (Rating::Easy, 8.2956, 1.0, "2026-09-28", 8),
        ];
        for (rating, stability, difficulty, due, interval) in cases {
            let out = review_default(CardState::default(), rating, day);
            assert_near(out.stability, stability, "stability");
            assert_near(out.difficulty, difficulty, "difficulty");
            assert_eq!(out.due.to_string(), due, "{rating:?} due");
            assert_eq!(out.interval_days, interval, "{rating:?} interval");
        }
    }

    /// Zweite Bewertung **am selben Tag** — der Kurzzeit-Zweig. Sollwerte
    /// aus der Referenz, mit `st1 = Good`.
    #[test]
    fn kurzzeit_zweig_am_selben_tag() {
        let day = d(2026, 9, 20);
        let first = review_default(CardState::default(), Rating::Good, day);
        let state = CardState {
            stability: Some(first.stability),
            difficulty: Some(first.difficulty),
            last_review: Some(day),
        };
        let cases = [
            (Rating::Again, 0.775084, 7.394503, "2026-09-21", 1),
            (Rating::Hard, 2.3065, 4.752858, "2026-09-22", 2),
            (Rating::Good, 2.3065, 2.111214, "2026-09-22", 2),
            (Rating::Easy, 3.946054, 1.0, "2026-09-24", 4),
        ];
        for (rating, stability, difficulty, due, interval) in cases {
            let out = review_default(state, rating, day);
            assert_near(out.stability, stability, "stability");
            assert_near(out.difficulty, difficulty, "difficulty");
            assert_eq!(out.due.to_string(), due, "{rating:?} due");
            assert_eq!(out.interval_days, interval, "{rating:?} interval");
        }
    }

    /// Mehrtagiger Verlauf — Sollwerte real erzeugt aus `review_state` mit
    /// echten Tagesabstaenden und fortgeschriebenem Zustand.
    #[test]
    fn verlauf_mehrtagig() {
        let start = d(2026, 9, 20);
        let runs: [(&[(i64, Rating)], &[(&str, f64, f64, &str, i64)]); 3] = [
            (
                &[
                    (0, Rating::Good),
                    (2, Rating::Good),
                    (6, Rating::Good),
                    (20, Rating::Good),
                ],
                &[
                    ("2026-09-22", 2.3065, 2.118104, "2026-09-22", 2),
                    ("2026-10-03", 10.964332, 2.111214, "2026-10-03", 11),
                    ("2026-10-23", 26.842752, 2.104331, "2026-10-23", 27),
                    ("2026-12-21", 72.020255, 2.097455, "2026-12-21", 72),
                ],
            ),
            (
                &[
                    (0, Rating::Good),
                    (2, Rating::Again),
                    (2, Rating::Good),
                    (3, Rating::Good),
                ],
                &[
                    ("2026-09-22", 2.3065, 2.118104, "2026-09-22", 2),
                    ("2026-09-23", 0.60758, 7.394503, "2026-09-23", 1),
                    ("2026-09-23", 0.659674, 7.382337, "2026-09-23", 1),
                    ("2026-09-25", 2.487902, 7.370183, "2026-09-25", 2),
                ],
            ),
            (
                &[
                    (0, Rating::Easy),
                    (10, Rating::Hard),
                    (30, Rating::Again),
                    (31, Rating::Easy),
                ],
                &[
                    ("2026-09-28", 8.2956, 1.0, "2026-09-28", 8),
                    ("2026-10-30", 29.826527, 4.010609, "2026-10-30", 30),
                    ("2026-10-22", 2.254773, 8.016556, "2026-10-22", 2),
                    ("2026-10-26", 5.406001, 7.33901, "2026-10-26", 5),
                ],
            ),
        ];

        for (steps, expected) in runs {
            let mut state = CardState::default();
            for (i, (offset, rating)) in steps.iter().enumerate() {
                let day = start + chrono::Duration::days(*offset);
                let out = review_default(state, *rating, day);
                let (want_due, want_stability, want_difficulty, _, want_interval) = expected[i];
                assert_near(out.stability, want_stability, "stability");
                assert_near(out.difficulty, want_difficulty, "difficulty");
                assert_eq!(out.due.to_string(), want_due, "due");
                assert_eq!(out.interval_days, want_interval, "interval");
                state = CardState {
                    stability: Some(out.stability),
                    difficulty: Some(out.difficulty),
                    last_review: Some(day),
                };
            }
        }
    }

    /// Grade-Umsetzung: `0` (Alt-Historie) zaehlt lesend als `Again`,
    /// 5 ist ein Fehler.
    #[test]
    fn grade_umsetzung() {
        assert_eq!(Rating::from_grade(0), Ok(Rating::Again));
        assert_eq!(Rating::from_grade(1), Ok(Rating::Again));
        assert_eq!(Rating::from_grade(4), Ok(Rating::Easy));
        assert_eq!(Rating::from_grade(5), Err(FsrsError::Grade(5)));
        assert_eq!(Rating::Again.grade(), 1);
        assert_eq!(Rating::Easy.grade(), 4);
        assert!(!Rating::Again.ok());
        assert!(Rating::Hard.ok());
    }

    /// `round_ties_even` rundet half-to-even, nicht kaufmaennisch wie
    /// `f64::round`.
    #[test]
    fn rundung_ist_bankers() {
        assert_eq!(round_ties_even(0.5), 0.0);
        assert_eq!(round_ties_even(1.5), 2.0);
        assert_eq!(round_ties_even(2.5), 2.0);
        // Gegenprobe: kaufmaennisch waere hier 3.
        assert_ne!(3.0f64.round(), round_ties_even(2.5));
    }
}