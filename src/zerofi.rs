//! ZeroFi mode-4 markets as V10 pools: a market, its vaults, its vault
//! states, its mode-4 authority account and the instructions sysvar. The
//! executor quotes every market at lane 24, the lane an unclassified CPI
//! caller gets.
use crate::v10::read;
use anyhow::{ensure, Result};
use solana_sdk::{account::Account, pubkey, pubkey::Pubkey};

pub const ZEROFI: Pubkey = pubkey!("ZERor4xhbUycZ6gb9ntrhqscUcZmAbQDjEAtCf4hbZY");

const MARKET_LEN: usize = 0x9520;
const VAULT_STATE_LEN: usize = 0x430;
/// The shortest authority account the executor accepts.
const AUTHORITY_MIN_LEN: usize = 0x40;
/// The market's base and quote mints, then its base and quote vaults.
pub(crate) const MARKET_PAIR: (usize, usize, usize, usize) = (0x48, 0x68, 0x88, 0xc8);
/// The market's base and quote vault-state accounts.
const MARKET_BASE_VAULT_STATE: usize = 0xa8;
const MARKET_QUOTE_VAULT_STATE: usize = 0xe8;
/// Where a mode-4 market holds its authority (oracle) account's key.
const MARKET_AUTHORITY: usize = 0x888;
/// Zero while the market's mode-4 extension is enabled; ZeroFi fails swaps
/// through a market that sets it.
const MODE4_EXTENSION_FLAG: usize = 0x10c;
/// Nonzero while the market quotes swaps.
const QUOTE_ENABLED: usize = 0x744;
/// 4 for a mode-4 market, the only mode the executor trades.
const QUOTE_MODE: usize = 0x747;

/// Whether `data` is a ZeroFi mode-4 market's account with its vault states
/// and authority set.
pub(crate) fn is_market(data: &[u8]) -> bool {
    let key_set = |offset: usize| data[offset..offset + 32] != [0; 32];
    data.len() == MARKET_LEN
        && data[QUOTE_MODE] == 4
        && key_set(MARKET_BASE_VAULT_STATE)
        && key_set(MARKET_QUOTE_VAULT_STATE)
        && key_set(MARKET_AUTHORITY)
}

/// A mode-4 market's vault states, base then quote, and its authority.
pub(crate) fn market_keys(data: &[u8]) -> Result<([Pubkey; 2], Pubkey)> {
    ensure!(is_market(data), "invalid ZeroFi mode-4 market");
    let key = |offset| read(data, offset).map(Pubkey::new_from_array);
    Ok((
        [
            key(MARKET_BASE_VAULT_STATE)?,
            key(MARKET_QUOTE_VAULT_STATE)?,
        ],
        key(MARKET_AUTHORITY)?,
    ))
}

/// Checks that the executor can quote `market` from `data`, with `fetched`
/// returning an account or `None` where it does not exist. The executor
/// rejects a transaction listing a vault state that is not ZeroFi's at its
/// exact length, or a shorter authority, and quotes nothing from a disabled
/// market. ZeroFi fails swaps through a market whose mode-4 extension is
/// disabled.
pub fn check_market<'a>(
    market: &Pubkey,
    data: &[u8],
    fetched: impl Fn(&Pubkey) -> Result<Option<&'a Account>>,
) -> Result<()> {
    let (vault_states, authority) = market_keys(data)?;
    ensure!(
        data[QUOTE_ENABLED] != 0,
        "ZeroFi market {market} is not quoting"
    );
    ensure!(
        data[MODE4_EXTENSION_FLAG] == 0,
        "ZeroFi market {market} has its mode-4 extension disabled"
    );
    for state in vault_states {
        ensure!(
            fetched(&state)?
                .is_some_and(|state| state.owner == ZEROFI && state.data.len() == VAULT_STATE_LEN),
            "ZeroFi market {market} has a missing or invalid vault state"
        );
    }
    ensure!(
        fetched(&authority)?.is_some_and(|authority| authority.data.len() >= AUTHORITY_MIN_LEN),
        "ZeroFi market {market} has a missing or short authority"
    );
    Ok(())
}
