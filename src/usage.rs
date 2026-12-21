//! Recuento propio de peticiones y tokens, por proveedor y día (UTC).

use std::{
    collections::BTreeMap,
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};

use crate::provider::Provider;

const KEPT_DAYS: u64 = 30;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Count {
    pub requests: u64,
    pub tokens: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct History(BTreeMap<Provider, BTreeMap<u64, Count>>);

/// Días transcurridos desde 1970 en UTC, que es cuando reinicia OpenRouter.
pub fn today() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs() / 86_400)
}

impl History {
    pub fn add(&mut self, provider: Provider, today: u64, count: Count) {
        let days = self.0.entry(provider).or_default();
        days.retain(|day, _| day + KEPT_DAYS > today);
        let day = days.entry(today).or_default();
        day.requests += count.requests;
        day.tokens += count.tokens;
    }

    /// Suma de los últimos `days` días, incluido hoy.
    pub fn total(&self, provider: Provider, today: u64, days: u64) -> Count {
        let mut total = Count::default();
        for (day, count) in self.0.get(&provider).into_iter().flatten() {
            if *day <= today && day + days > today {
                total.requests += count.requests;
                total.tokens += count.tokens;
            }
        }
        total
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adds_by_day_and_week_and_forgets_old_days() {
        let one = Count {
            requests: 1,
            tokens: 10,
        };
        let mut history = History::default();
        for day in [100, 124, 130, 130] {
            history.add(Provider::Groq, day, one);
        }
        assert_eq!(history.total(Provider::Groq, 130, 1).requests, 2);
        assert_eq!(history.total(Provider::Groq, 130, 7).tokens, 30);
        assert_eq!(history.total(Provider::Groq, 130, 365).requests, 3);
        assert_eq!(history.total(Provider::Nvidia, 130, 7), Count::default());
    }

    #[test]
    fn survives_a_round_trip_to_disk_format() {
        let mut history = History::default();
        history.add(Provider::OpenRouter, 5, Count::default());
        let text = serde_json::to_string(&history).unwrap();
        assert_eq!(serde_json::from_str::<History>(&text).unwrap(), history);
    }
}
