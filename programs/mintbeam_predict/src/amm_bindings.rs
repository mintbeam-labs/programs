//! CPI client of the third-party pm-AMM, generated from `idls/pm_amm.json`
//! (copy of the IDL in `vendor/pm-amm`, commit d5b407b6). Used only through
//! `amm_adapter`. The module-level allow covers generated code that mirrors an AMM
//! instruction with 10 arguments: that signature is the AMM's, not ours.
#![allow(clippy::too_many_arguments)]

use anchor_lang::prelude::*;

declare_program!(pm_amm);
