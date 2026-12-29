//! Clock cycles from LLVM's own Lanai backend, which Google wrote. No public manual
//! gives timings.
//!
//! Source: `LanaiSchedule.td` and `LanaiInstrInfo.td` in LLVM 23.1.7. An instruction
//! in a delay slot counts on its own.
use isa_spec::{
    cost::{CostTable, cycles},
    instruction_semantics::{field_is, select},
};

pub fn table() -> CostTable {
    let groups = ["rm", "rrm", "sls", "spls"];
    let loads = groups.map(|group| format!("{group}_load"));
    // Without a timing in LLVM. They are a load (2) and a jump (1), and the higher
    // cost counts.
    let jumps = groups.map(|group| format!("{group}_load_pc"));
    // `sls` has no base register to update.
    let updating = ["rm", "rrm", "spls"];
    let updating_loads = updating.map(|group| format!("{group}_load_wb"));
    let updating_jumps = updating.map(|group| format!("{group}_load_pc_wb"));

    CostTable::new("LLVM's model of Lanai")
        // `WriteALU` has latency 1.
        .row(
            [
                "add", "addc", "sub", "subb", "and", "or", "xor", "sh", "sha",
            ]
            .iter()
            .flat_map(|op| [format!("{op}_ri"), format!("{op}_rr")]),
            1,
        )
        .row(["popc", "leadz", "trailz", "rr_select", "scc", "sli"], 1)
        // No timing given.
        .row(["br", "brr"], 1)
        // `WriteLD` and `WriteLDSW` have latency 2.
        .row(loads.into_iter().chain(updating_loads), 2)
        .row(jumps.into_iter().chain(updating_jumps), 2)
        // How long they use the memory unit: `IIC_ST` 1 cycle, and `IIC_STSW`, for
        // 8 and 16 bits, 2.
        .row(["rm_store", "rm_store_wb", "sls_store"], 1)
        .row(["spls_store", "spls_store_wb"], 2)
        // With a shift in the address, only whole words.
        .row(["rrm_store/shift", "rrm_store_wb/shift"], 1)
        .row(
            ["rrm_store", "rrm_store_wb"],
            select(field_is("yl", 0b01, 2), cycles(1), cycles(2)),
        )
}
