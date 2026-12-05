//! GoonFi v2 markets as V10 pools: a market, its vaults, its oracle, the
//! program's bloom account and the instructions sysvar the program
//! classifies its caller with. The executor quotes every market at the
//! program's default pricing class.
use executor_v10_abi::cost;
use solana_sdk::{instruction::Instruction, pubkey, pubkey::Pubkey};

pub const GOONFI_V2: Pubkey = pubkey!("goonuddtQRrWqqn5nFyczVKaie28f3kDkHWkHtURSLE");
/// The global account every swap takes.
pub(crate) const BLOOM: Pubkey = pubkey!("BNrK9LpEn65QA4TyBLVSMdngW3XHj3xLfFPwGdCBv8wV");

const MARKET_LEN: usize = 2048;
const MARKET_DISCRIMINATOR: [u8; 8] = 0x9a32_5834_352f_bc30u64.to_le_bytes();
/// The market's base and quote mints, then its base and quote vaults.
pub(crate) const MARKET_PAIR: (usize, usize, usize, usize) = (0x50, 0x70, 0x90, 0xB0);
/// Where a market holds its oracle's key.
pub(crate) const MARKET_ORACLE: usize = 0xD0;

/// Whether `data` is a GoonFi v2 market's account.
pub(crate) fn is_market(data: &[u8]) -> bool {
    data.len() == MARKET_LEN && data.starts_with(&MARKET_DISCRIMINATOR)
}

/// What a swap spends reading the instructions sysvar of a transaction
/// whose only instruction is `instruction`.
pub(crate) fn listing_cu(instruction: &Instruction) -> u32 {
    // The instruction count and the current index.
    const HEADER: usize = 4;
    // An offset, an account count, a program and a data length.
    const INSTRUCTION: usize = 38;
    // A flag byte and a key.
    const ACCOUNT: usize = 33;
    cost::goonfi_listing_cu(
        HEADER + INSTRUCTION + ACCOUNT * instruction.accounts.len() + instruction.data.len(),
    )
}
