//! Scorch pairs as V10 pools: wrapper program, pair config, vaults, pool
//! authority, core program, orderbook, asset configs, memo program, and
//! instructions sysvar.
use crate::v10::{read, TOKEN_2022};
use anyhow::{ensure, Result};
use executor_v10_abi::cost;
use solana_sdk::{instruction::Instruction, pubkey, pubkey::Pubkey};

pub const SCORCH: Pubkey = pubkey!("SCoRcH8c2dpjvcJD6FiPbCSQyQgu3PcUAWj2Xxx3mqn");
pub const SCORCH_CORE: Pubkey = pubkey!("ojh19ojaKduoJZuaJADhcVGp4xt1TcdAvZmpVsCorch");
pub(crate) const SCORCH_ORDERBOOK: Pubkey = pubkey!("HLixVmXdBqzP1sXT9au4BHcvUjDgx5ev16cEJdd9tUSM");
pub(crate) const SCORCH_POOL_AUTHORITY: Pubkey =
    pubkey!("EHcege7dok1iYs7SxL2XzDPvhg6XzMVcx2V5SkMUurJP");

const PAIR_MIN_LEN: usize = 658;
const ASSET_MIN_LEN: usize = 592;
const ORDERBOOK_MIN_LEN: usize = 0xd2 + 0x20 * 96;

const PAIR_TAG: u8 = 2;
pub(crate) const ASSET_TAG: u8 = 1;
const ORDERBOOK_TAG: u8 = 0;

const PAIR_ASSET0_INDEX: usize = 0x0e;
const PAIR_ASSET1_INDEX: usize = 0x50;
const ASSET_INDEX: usize = 0x0e;
const ASSET_MINT: usize = 0x10;
const ASSET_VAULT: usize = 0x30;

/// The pair's canonical `(asset0, asset1)` mints and vaults.
pub(crate) const PAIR_LAYOUT: (usize, usize, usize, usize) = (0x10, 0x52, 0x30, 0x72);

pub(crate) fn is_pair(data: &[u8]) -> bool {
    data.len() >= PAIR_MIN_LEN && data[0] == PAIR_TAG
}

pub(crate) fn is_active_pair(data: &[u8]) -> bool {
    is_pair(data) && (data[1] & 1) != 0
}

pub(crate) fn pair_asset_indices(data: &[u8]) -> Result<[u16; 2]> {
    ensure!(is_pair(data), "invalid Scorch pair config");
    Ok([
        u16::from_le_bytes(read(data, PAIR_ASSET0_INDEX)?),
        u16::from_le_bytes(read(data, PAIR_ASSET1_INDEX)?),
    ])
}

pub(crate) fn is_active_asset(
    owner: Pubkey,
    data: &[u8],
    expected_index: u16,
    expected_mint: Pubkey,
    expected_vault: Pubkey,
) -> bool {
    owner == SCORCH_CORE
        && data.len() >= ASSET_MIN_LEN
        && data[0] == ASSET_TAG
        && (data[1] & 1) != 0
        && read::<2>(data, ASSET_INDEX).ok().map(u16::from_le_bytes) == Some(expected_index)
        && data.get(ASSET_MINT..ASSET_MINT + 32) == Some(expected_mint.as_ref())
        && data.get(ASSET_VAULT..ASSET_VAULT + 32) == Some(expected_vault.as_ref())
}

pub(crate) fn is_active_orderbook(owner: Pubkey, data: &[u8]) -> bool {
    owner == SCORCH_CORE
        && data.len() >= ORDERBOOK_MIN_LEN
        && data[0] == ORDERBOOK_TAG
        && (data[1] & 1) != 0
}

pub(crate) fn has_permanent_delegate(owner: Pubkey, data: &[u8]) -> bool {
    if owner != TOKEN_2022 {
        return false;
    }
    const EXTENSIONS_OFFSET: usize = 166;
    if data.len() <= 82 || data.get(EXTENSIONS_OFFSET - 1) != Some(&1) {
        return false;
    }
    let mut entries = &data[EXTENSIONS_OFFSET..];
    while entries.len() >= 4 {
        let tag = u16::from_le_bytes([entries[0], entries[1]]);
        let len = usize::from(u16::from_le_bytes([entries[2], entries[3]]));
        if tag == 0 {
            return false;
        }
        let Some(body) = entries.get(4..4 + len) else {
            return false;
        };
        if tag == 12 && body.len() == 32 && body.iter().any(|&b| b != 0) {
            return true;
        }
        entries = &entries[4 + len..];
    }
    false
}

/// What a swap spends scanning the instructions sysvar of a transaction whose
/// only instruction is `instruction`.
pub(crate) fn listing_cu(instruction: &Instruction) -> u32 {
    const HEADER: usize = 4;
    const INSTRUCTION: usize = 38;
    const ACCOUNT: usize = 33;
    cost::scorch_listing_cu(
        HEADER + INSTRUCTION + ACCOUNT * instruction.accounts.len() + instruction.data.len(),
    )
}
