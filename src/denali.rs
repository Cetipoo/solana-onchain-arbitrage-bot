//! Denali markets as V10 pools: a market, its vaults, its canonical oracle PDA,
//! the program's global config, and its event authority.
use crate::v10::{PoolPair, TOKEN_2022};
use anyhow::{ensure, Context, Result};
use executor_v10_abi::cost::DENALI_ORACLE_PDA_REJECT_CU;
use solana_sdk::{account::Account, instruction::AccountMeta, pubkey, pubkey::Pubkey};

pub const DENALI: Pubkey = pubkey!("DNL1tgEj3nJovHw9jtyCCQD3arssCJzkmpDizknwzey4");
pub(crate) const DENALI_ORACLE: Pubkey = pubkey!("DZNTS5ujuiyx1mazqCPdYPzEyE2VrTPPb6QbqBUftJbY");
pub(crate) const DENALI_CONFIG: Pubkey = pubkey!("46TF9vo4oqnLuY7LrueQybyJoLsgMeauUhTHFYfcgFyJ");
pub(crate) const DENALI_EVENT_AUTHORITY: Pubkey =
    pubkey!("3uT9abA5xgW3a499E4Qq5b19Dhy7jMmWFBEkcrW4twXd");

pub(crate) const MARKET_DISCRIMINATOR: [u8; 8] = [0xdb, 0xbe, 0xd5, 0x37, 0x00, 0xe3, 0xc6, 0x9a];
pub(crate) const CONFIG_DISCRIMINATOR: [u8; 8] = [0xc4, 0xd2, 0x5a, 0xe7, 0x90, 0x95, 0x8c, 0x3f];
pub(crate) const ORACLE_DISCRIMINATOR: [u8; 8] = [0xbe, 0x4f, 0x2a, 0xe2, 0x31, 0x7c, 0xda, 0x7a];

pub(crate) const MARKET_LEN: usize = 517;
pub(crate) const ORACLE_LEN: usize = 105;
pub(crate) const CONFIG_LEN: usize = 139;

const MAX_BUCKETS: usize = 10;
const MAX_DECIMAL_DIFF: u8 = 19;

const CONFIG_GLOBAL_PAUSED: usize = 136;

const BASE_MINT: usize = 72;
const QUOTE_MINT: usize = 104;
const BASE_VAULT: usize = 136;
const QUOTE_VAULT: usize = 168;
const BASE_DECIMALS: usize = 200;
const QUOTE_DECIMALS: usize = 201;
const MAX_BASE_IN: usize = 203;
const MAX_QUOTE_IN: usize = 211;
const TRADING_PARAMS: usize = 275;
const MARKET_PAUSED: usize = 442;
const BASE_TO_QUOTE_DISABLED: usize = 443;
const QUOTE_TO_BASE_DISABLED: usize = 444;

const ORACLE_PRICE_Q64: usize = 64;
const ORACLE_SLOT: usize = 80;

/// The market's base and quote mints, then its base and quote vaults.
pub(crate) const MARKET_PAIR: (usize, usize, usize, usize) =
    (BASE_MINT, QUOTE_MINT, BASE_VAULT, QUOTE_VAULT);

/// Canonical oracle PDA and bump for `market` under `DENALI_ORACLE`.
pub(crate) fn oracle_with_bump(market: &Pubkey) -> (Pubkey, u8) {
    Pubkey::find_program_address(&[b"oracle", market.as_ref()], &DENALI_ORACLE)
}

/// Canonical oracle PDA for `market` under `DENALI_ORACLE`.
pub(crate) fn oracle(market: &Pubkey) -> Pubkey {
    oracle_with_bump(market).0
}

struct StrictMarket {
    paused: bool,
    base_to_quote_disabled: bool,
    quote_to_base_disabled: bool,
    max_base_in: u64,
    max_quote_in: u64,
}

/// Strictly validates a 517-byte Denali market account as the executor does.
fn parse_market_strict(data: &[u8]) -> Option<StrictMarket> {
    if data.len() != MARKET_LEN || data[..8] != MARKET_DISCRIMINATOR {
        return None;
    }
    let bucket_count = *data.get(TRADING_PARAMS + 30)?;
    if !(1..=MAX_BUCKETS as u8).contains(&bucket_count) {
        return None;
    }
    if read_i32(data, TRADING_PARAMS + 18)? < 0 {
        return None;
    }
    let max_excess_base = read_u64(data, TRADING_PARAMS + 8)?;
    let base_decimals = *data.get(BASE_DECIMALS)?;
    let quote_decimals = *data.get(QUOTE_DECIMALS)?;
    if max_excess_base == 0 || base_decimals.abs_diff(quote_decimals) > MAX_DECIMAL_DIFF {
        return None;
    }
    let mut previous = 0u64;
    let mut bucket_offset = TRADING_PARAMS + 31;
    for _ in 0..bucket_count {
        let cumulative_base_size = read_u64(data, bucket_offset)?;
        if cumulative_base_size <= previous {
            return None;
        }
        previous = cumulative_base_size;
        bucket_offset += 10;
    }
    Some(StrictMarket {
        paused: read_bool(data, MARKET_PAUSED)?,
        base_to_quote_disabled: read_bool(data, BASE_TO_QUOTE_DISABLED)?,
        quote_to_base_disabled: read_bool(data, QUOTE_TO_BASE_DISABLED)?,
        max_base_in: read_u64(data, MAX_BASE_IN)?,
        max_quote_in: read_u64(data, MAX_QUOTE_IN)?,
    })
}

/// Whether `data` is a strictly valid 517-byte Denali market account.
pub(crate) fn is_market(data: &[u8]) -> bool {
    parse_market_strict(data).is_some()
}

/// Whether `data` is a strictly valid, unpaused Denali market with at least
/// one enabled direction that has a positive per-trade input cap.
fn is_tradable_market(data: &[u8]) -> bool {
    parse_market_strict(data).is_some_and(|m| {
        !m.paused
            && ((!m.base_to_quote_disabled && m.max_base_in > 0)
                || (!m.quote_to_base_disabled && m.max_quote_in > 0))
    })
}

/// Slot of a valid Denali oracle account with a positive price, or `None`.
fn oracle_slot(owner: Pubkey, data: &[u8]) -> Option<u64> {
    if owner != DENALI_ORACLE || data.len() != ORACLE_LEN || data[..8] != ORACLE_DISCRIMINATOR {
        return None;
    }
    if read_u128(data, ORACLE_PRICE_Q64)? == 0 {
        return None;
    }
    read_u64(data, ORACLE_SLOT)
}

/// Whether an account is a valid, unpaused Denali global config account.
fn is_config_unpaused(owner: Pubkey, data: &[u8]) -> bool {
    owner == DENALI
        && data.len() == CONFIG_LEN
        && data[..8] == CONFIG_DISCRIMINATOR
        && read_bool(data, CONFIG_GLOBAL_PAUSED) == Some(false)
}

/// Whether a mint carries a Token-2022 extension Denali rejects
/// (`TransferFeeConfig`, `NonTransferable`, active `TransferHook`, or
/// malformed TLV).
fn unsupported_token2022_mint(owner: Pubkey, data: &[u8]) -> bool {
    if owner != TOKEN_2022 {
        return false;
    }
    const EXTENSIONS_OFFSET: usize = 166;
    if data.len() == 82 {
        return false;
    }
    if data.len() < EXTENSIONS_OFFSET || data[EXTENSIONS_OFFSET - 1] != 1 {
        return true;
    }
    let mut entries = &data[EXTENSIONS_OFFSET..];
    while !entries.is_empty() {
        if entries.iter().all(|&b| b == 0) {
            return false;
        }
        if entries.len() < 4 {
            return true;
        }
        let tag = u16::from_le_bytes([entries[0], entries[1]]);
        let len = usize::from(u16::from_le_bytes([entries[2], entries[3]]));
        if tag == 0 {
            return true;
        }
        let Some(body) = entries.get(4..4 + len) else {
            return true;
        };
        if tag == 1 || tag == 9 {
            return true;
        }
        if tag == 14 && (body.len() != 64 || body[32..64].iter().any(|&b| b != 0)) {
            return true;
        }
        entries = &entries[4 + len..];
    }
    false
}

/// Checks that the executor can quote `market` from `data`, with `fetched`
/// returning an account or `None` where it does not exist.
pub fn check_market<'a>(
    market: &Pubkey,
    data: &[u8],
    last_restart_slot: Option<u64>,
    fetched: impl Fn(&Pubkey) -> Result<Option<&'a Account>>,
) -> Result<()> {
    ensure!(
        is_tradable_market(data),
        "Denali market {market}: paused, zero-cap, or invalid"
    );
    let pair = PoolPair::read(DENALI, data)?;
    let oracle_key = oracle(market);
    let oracle_account = fetched(&oracle_key)?
        .with_context(|| format!("Denali market {market}: oracle {oracle_key} not found"))?;
    let slot = oracle_slot(oracle_account.owner, &oracle_account.data)
        .ok_or_else(|| anyhow::anyhow!("Denali market {market}: invalid oracle {oracle_key}"))?;
    if let Some(last_restart) = last_restart_slot {
        ensure!(
            slot > last_restart,
            "Denali market {market}: oracle slot {slot} <= last restart slot {last_restart}"
        );
    }
    let config = fetched(&DENALI_CONFIG)?
        .with_context(|| format!("Denali market {market}: config {DENALI_CONFIG} not found"))?;
    ensure!(
        is_config_unpaused(config.owner, &config.data),
        "Denali market {market}: global config {DENALI_CONFIG} is paused or invalid"
    );
    for mint_key in pair.mints {
        let mint = fetched(&mint_key)?
            .with_context(|| format!("Denali market {market}: mint {mint_key} not found"))?;
        ensure!(
            !unsupported_token2022_mint(mint.owner, &mint.data),
            "Denali market {market}: unsupported Token-2022 mint {mint_key}"
        );
    }
    Ok(())
}

/// Extra CU the executor spends deriving the canonical oracle PDA for every
/// Denali pool in `blocks`, beyond the base try included in
/// `Venue::Denali.cost().select`.
pub(crate) fn parse_cu<'a>(blocks: impl IntoIterator<Item = &'a [AccountMeta]>) -> u32 {
    blocks
        .into_iter()
        .filter_map(|block| {
            (block.first().is_some_and(|meta| meta.pubkey == DENALI))
                .then(|| block.get(2).map(|meta| oracle_with_bump(&meta.pubkey).1))
                .flatten()
        })
        .map(|bump| DENALI_ORACLE_PDA_REJECT_CU * (255 - u32::from(bump)))
        .sum()
}

fn read_bool(data: &[u8], offset: usize) -> Option<bool> {
    match *data.get(offset)? {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    }
}

fn read_i32(data: &[u8], offset: usize) -> Option<i32> {
    Some(i32::from_le_bytes(
        data.get(offset..offset + 4)?.try_into().ok()?,
    ))
}

fn read_u64(data: &[u8], offset: usize) -> Option<u64> {
    Some(u64::from_le_bytes(
        data.get(offset..offset + 8)?.try_into().ok()?,
    ))
}

fn read_u128(data: &[u8], offset: usize) -> Option<u128> {
    Some(u128::from_le_bytes(
        data.get(offset..offset + 16)?.try_into().ok()?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::v10::TOKEN;

    fn base_t22_mint(extra_len: usize) -> Vec<u8> {
        let mut data = vec![0u8; 166 + extra_len];
        data[45] = 1;
        data[165] = 1;
        data
    }

    fn valid_market_bytes() -> Vec<u8> {
        let mut d = vec![0u8; MARKET_LEN];
        d[..8].copy_from_slice(&MARKET_DISCRIMINATOR);
        d[BASE_DECIMALS] = 8;
        d[QUOTE_DECIMALS] = 6;
        d[TRADING_PARAMS + 8..TRADING_PARAMS + 16].copy_from_slice(&10_000u64.to_le_bytes());
        d[TRADING_PARAMS + 30] = 1;
        d[TRADING_PARAMS + 31..TRADING_PARAMS + 39].copy_from_slice(&1_000u64.to_le_bytes());
        d
    }

    #[test]
    fn fixed_pdas_match_program_seeds() {
        assert_eq!(
            Pubkey::find_program_address(&[b"config"], &DENALI).0,
            DENALI_CONFIG
        );
        assert_eq!(
            Pubkey::find_program_address(&[b"__event_authority"], &DENALI).0,
            DENALI_EVENT_AUTHORITY
        );
    }

    #[test]
    fn unsupported_token2022_mint_rejects_forbidden_extensions_and_malformed_tlv() {
        assert!(!unsupported_token2022_mint(TOKEN, &[0u8; 82]));

        let mut plain = vec![0u8; 82];
        plain[45] = 1;
        assert!(!unsupported_token2022_mint(TOKEN_2022, &plain));
        assert!(!unsupported_token2022_mint(TOKEN_2022, &base_t22_mint(8)));

        for (tag, len) in [(1u16, 108usize), (9u16, 0usize)] {
            let mut m = base_t22_mint(4 + len);
            m[166..168].copy_from_slice(&tag.to_le_bytes());
            m[168..170].copy_from_slice(&(len as u16).to_le_bytes());
            assert!(unsupported_token2022_mint(TOKEN_2022, &m), "tag {tag}");
        }

        let mut hook_inactive = base_t22_mint(4 + 64);
        hook_inactive[166..168].copy_from_slice(&14u16.to_le_bytes());
        hook_inactive[168..170].copy_from_slice(&64u16.to_le_bytes());
        assert!(!unsupported_token2022_mint(TOKEN_2022, &hook_inactive));
        let mut hook_active = hook_inactive.clone();
        hook_active[170 + 32] = 1;
        assert!(unsupported_token2022_mint(TOKEN_2022, &hook_active));
        let mut hook_short = base_t22_mint(4 + 32);
        hook_short[166..168].copy_from_slice(&14u16.to_le_bytes());
        hook_short[168..170].copy_from_slice(&32u16.to_le_bytes());
        assert!(unsupported_token2022_mint(TOKEN_2022, &hook_short));

        for tail_len in 1..=3 {
            let mut m = base_t22_mint(tail_len);
            m[166 + tail_len - 1] = 1;
            assert!(unsupported_token2022_mint(TOKEN_2022, &m));
        }

        let mut tag0_garbage = base_t22_mint(8);
        tag0_garbage[171] = 0xff;
        assert!(unsupported_token2022_mint(TOKEN_2022, &tag0_garbage));

        let mut truncated = base_t22_mint(6);
        truncated[166..168].copy_from_slice(&18u16.to_le_bytes());
        truncated[168..170].copy_from_slice(&64u16.to_le_bytes());
        assert!(unsupported_token2022_mint(TOKEN_2022, &truncated));

        let mut valid_ext = base_t22_mint(4 + 64 + 2);
        valid_ext[166..168].copy_from_slice(&18u16.to_le_bytes());
        valid_ext[168..170].copy_from_slice(&64u16.to_le_bytes());
        assert!(!unsupported_token2022_mint(TOKEN_2022, &valid_ext));
        let last = valid_ext.len() - 1;
        valid_ext[last] = 1;
        assert!(unsupported_token2022_mint(TOKEN_2022, &valid_ext));
    }

    #[test]
    fn is_tradable_market_requires_enabled_side_with_nonzero_cap() {
        let mut d = valid_market_bytes();
        assert!(is_market(&d));
        assert!(!is_tradable_market(&d));

        d[MAX_BASE_IN..MAX_BASE_IN + 8].copy_from_slice(&1_000u64.to_le_bytes());
        assert!(is_tradable_market(&d));
        d[BASE_TO_QUOTE_DISABLED] = 1;
        assert!(!is_tradable_market(&d));

        d[MAX_QUOTE_IN..MAX_QUOTE_IN + 8].copy_from_slice(&1_000u64.to_le_bytes());
        assert!(is_tradable_market(&d));
        d[QUOTE_TO_BASE_DISABLED] = 1;
        assert!(!is_tradable_market(&d));

        d[QUOTE_TO_BASE_DISABLED] = 0;
        assert!(is_tradable_market(&d));
        d[MARKET_PAUSED] = 1;
        assert!(!is_tradable_market(&d));
    }

    #[test]
    fn is_market_enforces_strict_invariants() {
        let base = valid_market_bytes();
        assert!(is_market(&base));

        for offset in [
            MARKET_PAUSED,
            BASE_TO_QUOTE_DISABLED,
            QUOTE_TO_BASE_DISABLED,
        ] {
            let mut m = base.clone();
            m[offset] = 2;
            assert!(!is_market(&m), "offset {offset}");
        }

        for count in [0u8, 11] {
            let mut m = base.clone();
            m[TRADING_PARAMS + 30] = count;
            assert!(!is_market(&m), "bucket_count {count}");
        }

        let mut m = base.clone();
        m[TRADING_PARAMS + 30] = 2;
        m[TRADING_PARAMS + 31..TRADING_PARAMS + 39].copy_from_slice(&1_000u64.to_le_bytes());
        m[TRADING_PARAMS + 41..TRADING_PARAMS + 49].copy_from_slice(&1_000u64.to_le_bytes());
        assert!(!is_market(&m));
        m[TRADING_PARAMS + 41..TRADING_PARAMS + 49].copy_from_slice(&1_001u64.to_le_bytes());
        assert!(is_market(&m));

        let mut neg_skew = base.clone();
        neg_skew[TRADING_PARAMS + 18..TRADING_PARAMS + 22].copy_from_slice(&(-1i32).to_le_bytes());
        assert!(!is_market(&neg_skew));

        let mut zero_excess = base.clone();
        zero_excess[TRADING_PARAMS + 8..TRADING_PARAMS + 16].fill(0);
        assert!(!is_market(&zero_excess));

        let mut huge_dec = base.clone();
        huge_dec[BASE_DECIMALS] = 20;
        huge_dec[QUOTE_DECIMALS] = 0;
        assert!(!is_market(&huge_dec));
        huge_dec[BASE_DECIMALS] = 19;
        assert!(is_market(&huge_dec));
    }
}
