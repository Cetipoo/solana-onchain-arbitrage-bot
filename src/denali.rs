//! Denali markets as V10 pools: a market, its vaults, its canonical oracle PDA,
//! global config, and event authority.
use crate::v10::{read, PoolPair, TOKEN_2022};
use anyhow::{ensure, Context, Result};
use executor_v10_abi::cost::DENALI_ORACLE_PDA_REJECT_CU;
use solana_sdk::{account::Account, instruction::AccountMeta, pubkey, pubkey::Pubkey};

pub const DENALI: Pubkey = pubkey!("DNL1tgEj3nJovHw9jtyCCQD3arssCJzkmpDizknwzey4");
const DENALI_ORACLE: Pubkey = pubkey!("DZNTS5ujuiyx1mazqCPdYPzEyE2VrTPPb6QbqBUftJbY");
pub(crate) const DENALI_CONFIG: Pubkey = pubkey!("46TF9vo4oqnLuY7LrueQybyJoLsgMeauUhTHFYfcgFyJ");
pub(crate) const DENALI_EVENT_AUTHORITY: Pubkey =
    pubkey!("3uT9abA5xgW3a499E4Qq5b19Dhy7jMmWFBEkcrW4twXd");

const MARKET_DISCRIMINATOR: [u8; 8] = [0xdb, 0xbe, 0xd5, 0x37, 0x00, 0xe3, 0xc6, 0x9a];
const CONFIG_DISCRIMINATOR: [u8; 8] = [0xc4, 0xd2, 0x5a, 0xe7, 0x90, 0x95, 0x8c, 0x3f];
const ORACLE_DISCRIMINATOR: [u8; 8] = [0xbe, 0x4f, 0x2a, 0xe2, 0x31, 0x7c, 0xda, 0x7a];

const MARKET_LEN: usize = 517;
const ORACLE_LEN: usize = 105;
const CONFIG_LEN: usize = 139;
const MAX_BUCKETS: u8 = 10;
const MAX_DECIMAL_DIFF: u8 = 19;

const BASE_DECIMALS: usize = 200;
const QUOTE_DECIMALS: usize = 201;
const MAX_BASE_IN: usize = 203;
const MAX_QUOTE_IN: usize = 211;
const TRADING_PARAMS: usize = 275;
const MARKET_PAUSED: usize = 442;
const BASE_TO_QUOTE_DISABLED: usize = 443;
const QUOTE_TO_BASE_DISABLED: usize = 444;
const CONFIG_GLOBAL_PAUSED: usize = 136;
const ORACLE_PRICE_Q64: usize = 64;
const ORACLE_SLOT: usize = 80;

/// The market's base and quote mints, then its base and quote vaults.
pub(crate) const MARKET_PAIR: (usize, usize, usize, usize) = (72, 104, 136, 168);

pub(crate) fn oracle_with_bump(market: &Pubkey) -> (Pubkey, u8) {
    Pubkey::find_program_address(&[b"oracle", market.as_ref()], &DENALI_ORACLE)
}

pub(crate) fn oracle(market: &Pubkey) -> Pubkey {
    oracle_with_bump(market).0
}

pub(crate) fn is_market(data: &[u8]) -> bool {
    if data.len() != MARKET_LEN || !data.starts_with(&MARKET_DISCRIMINATOR) {
        return false;
    }
    let bucket_count = data[TRADING_PARAMS + 30];
    if !(1..=MAX_BUCKETS).contains(&bucket_count) {
        return false;
    }
    let Ok(skew) = read::<4>(data, TRADING_PARAMS + 18).map(i32::from_le_bytes) else {
        return false;
    };
    let Ok(max_excess) = read::<8>(data, TRADING_PARAMS + 8).map(u64::from_le_bytes) else {
        return false;
    };
    if skew < 0
        || max_excess == 0
        || data[BASE_DECIMALS].abs_diff(data[QUOTE_DECIMALS]) > MAX_DECIMAL_DIFF
        || [
            MARKET_PAUSED,
            BASE_TO_QUOTE_DISABLED,
            QUOTE_TO_BASE_DISABLED,
        ]
        .iter()
        .any(|&o| data[o] > 1)
    {
        return false;
    }
    let mut prev = 0u64;
    for i in 0..usize::from(bucket_count) {
        let Ok(size) = read::<8>(data, TRADING_PARAMS + 31 + i * 10).map(u64::from_le_bytes) else {
            return false;
        };
        if size <= prev {
            return false;
        }
        prev = size;
    }
    true
}

fn unsupported_token2022_mint(owner: Pubkey, data: &[u8]) -> bool {
    if owner != TOKEN_2022 || data.len() == 82 {
        return false;
    }
    const EXTENSIONS_OFFSET: usize = 166;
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

pub fn check_market<'a>(
    market: &Pubkey,
    data: &[u8],
    last_restart_slot: Option<u64>,
    fetched: impl Fn(&Pubkey) -> Result<Option<&'a Account>>,
) -> Result<()> {
    ensure!(is_market(data), "invalid Denali market {market}");
    let max_base_in = u64::from_le_bytes(read(data, MAX_BASE_IN)?);
    let max_quote_in = u64::from_le_bytes(read(data, MAX_QUOTE_IN)?);
    ensure!(
        data[MARKET_PAUSED] == 0
            && ((data[BASE_TO_QUOTE_DISABLED] == 0 && max_base_in > 0)
                || (data[QUOTE_TO_BASE_DISABLED] == 0 && max_quote_in > 0)),
        "Denali market {market}: paused or zero-cap"
    );
    let pair = PoolPair::read(DENALI, data)?;
    let oracle_key = oracle(market);
    let oracle_account = fetched(&oracle_key)?
        .with_context(|| format!("Denali market {market}: oracle {oracle_key} not found"))?;
    ensure!(
        oracle_account.owner == DENALI_ORACLE
            && oracle_account.data.len() == ORACLE_LEN
            && oracle_account.data.starts_with(&ORACLE_DISCRIMINATOR)
            && u128::from_le_bytes(read(&oracle_account.data, ORACLE_PRICE_Q64)?) != 0,
        "Denali market {market}: invalid oracle {oracle_key}"
    );
    let slot = u64::from_le_bytes(read(&oracle_account.data, ORACLE_SLOT)?);
    if let Some(last_restart) = last_restart_slot {
        ensure!(
            slot > last_restart,
            "Denali market {market}: oracle slot {slot} <= last restart slot {last_restart}"
        );
    }
    let config = fetched(&DENALI_CONFIG)?
        .with_context(|| format!("Denali market {market}: config {DENALI_CONFIG} not found"))?;
    ensure!(
        config.owner == DENALI
            && config.data.len() == CONFIG_LEN
            && config.data.starts_with(&CONFIG_DISCRIMINATOR)
            && config.data[CONFIG_GLOBAL_PAUSED] == 0,
        "Denali market {market}: global config paused or invalid"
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
