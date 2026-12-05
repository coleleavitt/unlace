//! The EVM language decompiles hand-assembled bytecode from a raw image: stack slots fold
//! into values, `PUSH`+`JUMPI` becomes a branch, and a `PUSH32` decodes across its
//! `PUSHDATA` continuations.
use crate::common;
use common::{repo_root, run_unlace};

fn decompile(addr: &str) -> String {
    let bin = repo_root()
        .join("crates/unlace-cli/tests/fixtures/evm/branch_store.bin")
        .to_str()
        .unwrap()
        .to_owned();
    let (stdout, stderr, code) = run_unlace(&[
        "decompile",
        &bin,
        addr,
        "--raw-image",
        "--target",
        "EVM:BE:32:Cancun",
        "--base",
        "0",
    ]);
    assert_eq!(code, 0, "{stderr}");
    let lower = stdout.to_lowercase();
    assert!(!lower.contains("unimplemented"), "{stdout}");
    assert!(!lower.contains("bad instruction"), "{stdout}");
    stdout
}

/// `x = calldataload(4) * 3; if (100 < x) { mstore(0, x); return(0, 32) } sstore(0, x); stop`.
#[test]
fn evm_branch_and_store_decompile() {
    let out = decompile("0x0");
    assert!(out.contains("v1 = dat_4 * 3;"), "{out}");
    assert!(out.contains("if (100 < v1) {"), "{out}");
    assert!(out.contains("sstore(0,v1);"), "{out}");
    assert!(out.contains("evm_return(0,0x20);"), "{out}");
}

/// `PUSH32 0x0102..20; PUSH1 0; SSTORE; STOP`: the head and two continuations decode,
/// and the 256-bit value prints as one literal (option `wideconst`).
#[test]
fn evm_push32_continuations_decode() {
    let out = decompile("0x40");
    assert!(
        out.contains(
            "sstore(0,0x102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f20);"
        ),
        "{out}"
    );
}

/// Decompile the solc 0.8.26 `--optimize` runtime of `fixtures/evm/solc_token.sol` (ten public
/// functions, four of them outside the built-in ERC-20 list) with extra `--option` pairs.
fn decompile_solc_token(options: &[&str]) -> String {
    let fixtures = repo_root().join("crates/unlace-cli/tests/fixtures/evm");
    let bin = fixtures
        .join("solc_token_runtime.bin")
        .to_str()
        .unwrap()
        .to_owned();
    let mut args = vec![
        "decompile".to_owned(),
        bin,
        "0x0".to_owned(),
        "--raw-image".to_owned(),
        "--target".to_owned(),
        "EVM:BE:32:Cancun".to_owned(),
        "--base".to_owned(),
        "0".to_owned(),
    ];
    for pair in options.chunks(2) {
        args.push("--option".to_owned());
        args.push(pair[0].to_owned());
        args.push(if pair[1] == "<signatures>" {
            fixtures
                .join("solc_token_signatures.toml")
                .to_str()
                .unwrap()
                .to_owned()
        } else {
            pair[1].to_owned()
        });
    }
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let (stdout, stderr, code) = run_unlace(&refs);
    assert_eq!(code, 0, "{stderr}");
    stdout
}

fn named_selectors(out: &str) -> Vec<String> {
    out.lines()
        .filter_map(|l| {
            l.split_once("// warn: evmselectors: ")
                .map(|(_, n)| n.to_owned())
        })
        .collect()
}

/// A real solc runtime: the option is off by default and leaves the output as it was;
/// `on` names the six dispatcher branches the built-in ERC-20 list covers; a signature
/// file names all ten. The names are comments, so the code is unchanged either way.
#[test]
fn evmselectors_on_a_solc_runtime() {
    let off = decompile_solc_token(&[]);
    assert!(!off.contains("evmselectors"), "{off}");
    assert_eq!(off.matches("if (v1 == 0x").count(), 10, "{off}");

    let strip = |s: &str| -> String {
        s.lines()
            .map(|l| {
                l.split(" // warn: evmselectors:")
                    .next()
                    .unwrap()
                    .to_owned()
                    + "\n"
            })
            .collect()
    };

    let on = decompile_solc_token(&["evmselectors", "on"]);
    assert_eq!(
        named_selectors(&on),
        [
            "0x70a08231 dispatches to balanceOf(address)",
            "0xa9059cbb dispatches to transfer(address,uint256)",
            "0xdd62ed3e dispatches to allowance(address,address)",
            "0x06fdde03 dispatches to name()",
            "0x095ea7b3 dispatches to approve(address,uint256)",
            "0x18160ddd dispatches to totalSupply()",
        ]
    );
    assert_eq!(strip(&on), strip(&off));

    let file = decompile_solc_token(&["evmselectors", "<signatures>"]);
    assert_eq!(
        named_selectors(&file),
        [
            "0x40c10f19 dispatches to mint(address,uint256)",
            "0x70a08231 dispatches to balanceOf(address)",
            "0x8da5cb5b dispatches to owner()",
            "0xa9059cbb dispatches to transfer(address,uint256)",
            "0xdd62ed3e dispatches to allowance(address,address)",
            "0x06fdde03 dispatches to name()",
            "0x095ea7b3 dispatches to approve(address,uint256)",
            "0x13af4035 dispatches to setOwner(address)",
            "0x18160ddd dispatches to totalSupply()",
            "0x35faa416 dispatches to sweep()",
        ]
    );
    assert_eq!(strip(&file), strip(&off));
}
