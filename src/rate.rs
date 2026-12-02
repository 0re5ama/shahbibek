use crate::credentials::Token;
use std::{collections::HashMap, hash::Hash, net::IpAddr, sync::Mutex, time::Instant};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Scope {
    Access,
    NewBrowser,
    Character,
    Health,
}

type Window = (Instant, usize);

#[derive(Default)]
pub struct Limiter {
    windows: Mutex<Windows>,
}

#[derive(Default)]
struct Windows {
    global: HashMap<Scope, Window>,
    ip: HashMap<(Scope, IpAddr), Window>,
    browser: HashMap<Token, Window>,
    last_prune: Option<Instant>,
}

impl Limiter {
    pub fn allow(&self, scope: Scope, ip: IpAddr, browser: Option<Token>) -> bool {
        let mut windows = self.windows.lock().expect("rate limiter poisoned");
        let now = Instant::now();
        if windows
            .last_prune
            .is_none_or(|last| now.duration_since(last).as_secs() >= 60)
        {
            windows
                .ip
                .retain(|_, (start, _)| now.duration_since(*start).as_secs() < 60);
            windows
                .browser
                .retain(|_, (start, _)| now.duration_since(*start).as_secs() < 60);
            windows.last_prune = Some(now);
        }
        let (global_limit, ip_limit) = match scope {
            Scope::Access => (1800, 120),
            Scope::NewBrowser => (120, 12),
            Scope::Character => (2400, 240),
            Scope::Health => (600, 120),
        };
        if scope == Scope::Character
            && let Some(browser) = browser
            && !take(&mut windows.browser, browser, now, 90)
        {
            return false;
        }
        take(&mut windows.ip, (scope, ip), now, ip_limit)
            && take(&mut windows.global, scope, now, global_limit)
    }
}

fn take<K: Hash + Eq>(
    windows: &mut HashMap<K, Window>,
    key: K,
    now: Instant,
    limit: usize,
) -> bool {
    if windows.len() >= 8192 && !windows.contains_key(&key) {
        return false;
    }
    let (start, used) = windows.entry(key).or_insert((now, 0));
    if now.duration_since(*start).as_secs() >= 60 {
        *start = now;
        *used = 0;
    }
    if *used >= limit {
        return false;
    }
    *used += 1;
    true
}
