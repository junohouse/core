//! Household access credentials.
//!
//! Core is the source of truth: a code belongs to a [`Person`](crate::house::store::Person), and
//! panel assignments are desired state projected outward. A phone may submit a value it already
//! knows, or Core may generate one, but no read route returns a stored value. That is what makes
//! identity survive an app reinstall without turning the People API into a credential dump.

use crate::house::automation::unix_now;
use crate::house::store::{AccessCode, Store};
use anyhow::{Result, bail};
use ring::rand::{SecureRandom, SystemRandom};

pub const KINDS: [&str; 3] = ["permanent", "temporary", "rotating"];

#[derive(Debug, Clone)]
pub struct Created {
    pub access: AccessCode,
    /// Present only when Core generated the value. The API returns it once and never persists a
    /// reveal token, so a reload cannot turn into a secret-read path.
    pub generated: Option<String>,
}

#[allow(clippy::too_many_arguments)]
pub fn add(
    store: &Store,
    person: i64,
    label: &str,
    supplied: &str,
    digits: i64,
    kind: &str,
    valid_from: i64,
    valid_until: i64,
    rotation_days: i64,
) -> Result<Created> {
    if store.person(person)?.is_none() {
        bail!("no such person");
    }
    let label = label.trim();
    if label.is_empty() {
        bail!("an access code needs a label");
    }
    check_kind(kind)?;
    check_schedule(kind, valid_from, valid_until, rotation_days)?;

    let (code, generated) = if supplied.trim().is_empty() {
        let generated = generate(digits)?;
        (generated.clone(), Some(generated))
    } else {
        check_code(supplied.trim())?;
        if digits != 0 && supplied.trim().len() as i64 != digits {
            bail!("the code does not match the selected digit length");
        }
        (supplied.trim().to_string(), None)
    };
    let rotate_at = next_rotation(kind, rotation_days);
    let id = store.add_access_code(
        person,
        label,
        &code,
        kind,
        valid_from,
        valid_until,
        rotation_days,
        rotate_at,
    )?;
    let access = store
        .access_code(id)?
        .ok_or_else(|| anyhow::anyhow!("the access code was not saved"))?;
    Ok(Created { access, generated })
}

pub fn rotate(store: &Store, id: i64) -> Result<Created> {
    let current = store
        .access_code(id)?
        .ok_or_else(|| anyhow::anyhow!("no such access code"))?;
    let code = generate(current.digits)?;
    let rotate_at = next_rotation(&current.kind, current.rotation_days);
    store.rotate_access_code(id, &code, rotate_at)?;
    let access = store
        .access_code(id)?
        .ok_or_else(|| anyhow::anyhow!("the access code disappeared while rotating"))?;
    Ok(Created {
        access,
        generated: Some(code),
    })
}

fn check_kind(kind: &str) -> Result<()> {
    if !KINDS.contains(&kind) {
        bail!("kind must be one of {}", KINDS.join(", "));
    }
    Ok(())
}

fn check_schedule(kind: &str, from: i64, until: i64, rotation_days: i64) -> Result<()> {
    match kind {
        "temporary" => {
            if until <= unix_now() {
                bail!("a temporary code needs a future expiry");
            }
            if from > 0 && from >= until {
                bail!("the access window must start before it ends");
            }
            if rotation_days != 0 {
                bail!("a temporary code does not also rotate");
            }
        }
        "rotating" => {
            if !(1..=365).contains(&rotation_days) {
                bail!("a rotating code needs a 1–365 day interval");
            }
            if from != 0 || until != 0 {
                bail!("a rotating code does not use a temporary access window");
            }
        }
        _ if from != 0 || until != 0 || rotation_days != 0 => {
            bail!("a permanent code cannot have an expiry or rotation interval");
        }
        _ => {}
    }
    Ok(())
}

fn check_code(code: &str) -> Result<()> {
    if !matches!(code.len(), 4 | 6) || !code.bytes().all(|byte| byte.is_ascii_digit()) {
        bail!("an access code must be exactly 4 or 6 digits");
    }
    // Easy sequences are the codes people leave forever. Refuse only the two universal factory
    // patterns; broader PIN-strength rules would reject birthdays people deliberately chose.
    if code.bytes().all(|byte| byte == code.as_bytes()[0]) || matches!(code, "1234" | "123456") {
        bail!("choose a code that is not a repeated or factory-default sequence");
    }
    Ok(())
}

fn next_rotation(kind: &str, days: i64) -> i64 {
    (kind == "rotating")
        .then(|| unix_now().saturating_add(days.saturating_mul(86_400)))
        .unwrap_or(0)
}

fn generate(digits: i64) -> Result<String> {
    if !matches!(digits, 4 | 6) {
        bail!("generated access codes must be 4 or 6 digits");
    }
    let modulus = 10_u32.pow(digits as u32);
    // Rejection sampling avoids making the low end of the PIN space microscopically more likely
    // than the high end. It costs one four-byte draw almost every time.
    let ceiling = u32::MAX - (u32::MAX % modulus);
    let rng = SystemRandom::new();
    loop {
        let mut bytes = [0_u8; 4];
        rng.fill(&mut bytes)
            .map_err(|_| anyhow::anyhow!("no secure randomness available"))?;
        let number = u32::from_le_bytes(bytes);
        if number >= ceiling {
            continue;
        }
        let candidate = format!("{:0width$}", number % modulus, width = digits as usize);
        if check_code(&candidate).is_ok() {
            return Ok(candidate);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::site::people;

    #[test]
    fn the_read_shape_never_contains_the_secret() {
        let store = Store::memory().unwrap();
        let person = people::add(&store, "Sam", "", "owner").unwrap();
        let made = add(&store, person.id, "Alarm", "8472", 4, "permanent", 0, 0, 0).unwrap();

        let json = serde_json::to_value(&made.access).unwrap();
        assert!(json.get("code").is_none());
        assert_eq!(
            store
                .access_code_material(made.access.id)
                .unwrap()
                .unwrap()
                .code,
            "8472"
        );
    }

    #[test]
    fn generated_and_temporary_codes_keep_their_policy() {
        let store = Store::memory().unwrap();
        let person = people::add(&store, "Guest", "", "guest").unwrap();
        let until = unix_now() + 3600;
        let made = add(
            &store,
            person.id,
            "Tonight",
            "",
            6,
            "temporary",
            0,
            until,
            0,
        )
        .unwrap();

        let generated = made.generated.expect("returned once");
        assert_eq!(generated.len(), 6);
        assert!(generated.bytes().all(|b| b.is_ascii_digit()));
        assert_eq!(made.access.valid_until, until);
    }

    #[test]
    fn removal_is_refused_until_every_panel_is_unassigned() {
        let store = Store::memory().unwrap();
        let person = people::add(&store, "Sam", "", "owner").unwrap();
        let made = add(&store, person.id, "Alarm", "8472", 4, "permanent", 0, 0, 0).unwrap();
        store.desire_access_code(made.access.id, 42, true).unwrap();
        store
            .remove_access_code(made.access.id)
            .expect_err("a panel may still have it");
        store
            .forget_access_code_assignment(made.access.id, 42)
            .unwrap();
        assert!(store.remove_access_code(made.access.id).unwrap());
    }
}
