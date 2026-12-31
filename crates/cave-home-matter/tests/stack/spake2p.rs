// SPDX-License-Identifier: Apache-2.0
//! Two who know the same digits get the same key, without saying the digits:
//! `src/crypto/tests/SPAKE2P_RFC_test_vectors.h` of connectedhomeip, which are
//! those of the draft of SPAKE2+ that the Matter core specification uses
//! (3.10).

use crate::{TestResult, hex};
use cave_home_matter::spake2p::{Knowledge, Party, Verifier, matter_context};

const CONTEXT: &[u8] = b"SPAKE2+-P256-SHA256-HKDF draft-01";
const W0: &str = "e6887cf9bdfb7579c69bf47928a84514b5e355ac034863f7ffaf4390e67d798c";
const W1: &str = "24b5ae4abda868ec9336ffc3b78ee31c5755bef1759227ef5372ca139b94e512";
const L: &str = "0495645cfb74df6e58f9748bb83a86620bab7c82e107f57d6870da8cbcb2ff9f70\
                 63a14b6402c62f99afcb9706a4d1a143273259fe76f1c605a3639745a92154b9";

struct Example {
    names: [&'static [u8]; 2],
    x: &'static str,
    share_x: &'static str,
    y: &'static str,
    share_y: &'static str,
    key: &'static str,
    from_x: &'static str,
    from_y: &'static str,
}

const EXAMPLES: [Example; 2] = [
    Example {
        names: [b"client", b"server"],
        x: "8b0f3f383905cf3a3bb955ef8fb62e24849dd349a05ca79aafb18041d30cbdb6",
        share_x: "04af09987a593d3bac8694b123839422c3cc87e37d6b41c1d630f000dd64980e53\
                  7ae704bcede04ea3bec9b7475b32fa2ca3b684be14d11645e38ea6609eb39e7e",
        y: "2e0895b0e763d6d5a9564433e64ac3cac74ff897f6c3445247ba1bab40082a91",
        share_y: "04417592620aebf9fd203616bbb9f121b730c258b286f890c5f19fea833a9c900c\
                  be9057bc549a3e19975be9927f0e7614f08d1f0a108eede5fd7eb5624584a4f4",
        key: "801db297654816eb4f02868129b9dc89",
        from_x: "d4376f2da9c72226dd151b77c2919071155fc22a2068d90b5faa6c78c11e77dd",
        from_y: "0660a680663e8c5695956fb22dff298b1d07a526cf3cc591adfecd1f6ef6e02e",
    },
    Example {
        names: [b"", b""],
        x: "5b478619804f4938d361fbba3a20648725222f0a54cc4c876139efe7d9a21786",
        share_x: "04a6db23d001723fb01fcfc9d08746c3c2a0a3feff8635d29cad2853e735862342\
                  5cf39712e928054561ba71e2dc11f300f1760e71eb177021a8f85e78689071cd",
        y: "766770dad8c8eecba936823c0aed044b8c3c4f7655e8beec44a15dcbcaf78e5e",
        share_y: "04390d29bf185c3abf99f150ae7c13388c82b6be0c07b1b8d90d26853e84374bbd\
                  c82becdb978ca3792f472424106a2578012752c11938fcf60a41df75ff7cf947",
        key: "ea3276d68334576097e04b19ee5a3a8b",
        from_x: "71d9412779b6c45a2c615c9df3f1fd93dc0aaf63104da8ece4aa1b5a3a415fea",
        from_y: "095dc0400355cc233fde7437811815b3c1524aae80fd4e6810cf531cf11d20e3",
    },
];

fn knowledge() -> TestResult<Knowledge> {
    let part = |text: &str| -> TestResult<[u8; 32]> { Ok(hex(text)?.as_slice().try_into()?) };
    Ok(Knowledge::from_parts(&part(W0)?, &part(W1)?)?)
}

#[test]
fn both_sides_get_the_key_of_the_example() -> TestResult {
    let knowledge = knowledge()?;
    assert_eq!(
        hex::encode(knowledge.verifier().point()),
        hex::encode(hex(L)?)
    );
    for example in EXAMPLES {
        let secret = |text: &str| -> TestResult<[u8; 32]> { Ok(hex(text)?.as_slice().try_into()?) };
        let hub = Party::prover_with(&knowledge, &secret(example.x)?)?;
        let device = Party::verifier_with(&knowledge.verifier(), &secret(example.y)?)?;
        assert_eq!(hub.share().as_slice(), hex(example.share_x)?);
        assert_eq!(device.share().as_slice(), hex(example.share_y)?);
        let [a, b] = example.names;
        let of_hub = hub.finish_as(CONTEXT, a, b, device.share())?;
        let of_device = device.finish_as(CONTEXT, a, b, hub.share())?;
        for proofs in [&of_hub, &of_device] {
            assert_eq!(hex::encode(proofs.key), example.key);
            assert_eq!(hex::encode(proofs.of_prover), example.from_x);
            assert_eq!(hex::encode(proofs.of_verifier), example.from_y);
        }
    }
    Ok(())
}

/// The passcode 20202021 with the salt `SPAKE2P Key Salt` and 1000 rounds:
/// `CHIP_DEVICE_CONFIG_USE_TEST_SPAKE2P_VERIFIER`,
/// `src/include/platform/CHIPDeviceConfig.h`.
#[test]
fn the_digits_become_the_numbers_of_the_reference_device() -> TestResult {
    let verifier = Knowledge::from_passcode(20_202_021, b"SPAKE2P Key Salt", 1000)?.verifier();
    let mut bytes = verifier.w0().to_vec();
    bytes.extend(verifier.point());
    assert_eq!(
        hex::encode(&bytes),
        "b96170aae803346884724fe9a3b287c30330c2a660375d17bb205a8cf1aecb350457f8ab79ee253ab6a8e46bb09e543ae422736de501e3db37d441fe344920d09548e4c18240630c4ff4913c53513839b7c07fcc0627a1b8573a149fcd1fa466cf"
    );
    let read = Verifier::from_bytes(&bytes)?;
    assert_eq!(read.point(), verifier.point());
    Ok(())
}

#[test]
fn other_digits_are_another_key() -> TestResult {
    let salt = [7; 16];
    let knows = |passcode| Knowledge::from_passcode(passcode, &salt, 1000);
    let context = matter_context(b"request", b"response");
    let device = Party::verifier(&knows(20_202_021)?.verifier());
    let hub = Party::prover(&knows(20_202_022)?);
    let of_hub = hub.finish(&context, device.share())?;
    let of_device = device.finish(&context, hub.share())?;
    assert_ne!(of_hub.key, of_device.key);
    assert_ne!(of_hub.of_prover, of_device.of_prover);
    // Other messages before it are another key as well.
    let other = matter_context(b"request", b"another response");
    assert_ne!(of_device.key, device.finish(&other, hub.share())?.key);
    Ok(())
}

#[test]
fn a_share_that_is_no_point_is_refused() -> TestResult {
    let hub = Party::prover(&knowledge()?);
    let mut share = *hub.share();
    assert!(hub.finish(&[0; 32], &[0; 65]).is_err());
    share[64] ^= 1;
    assert!(hub.finish(&[0; 32], &share).is_err());
    Ok(())
}

/// Whoever has listened and knows the number of an earlier pairing could try
/// out digits with it.
#[test]
fn every_pairing_has_a_number_of_its_own() -> TestResult {
    let knowledge = knowledge()?;
    let hub = || *Party::prover(&knowledge).share();
    let device = || *Party::verifier(&knowledge.verifier()).share();
    assert_ne!(hub(), hub());
    assert_ne!(device(), device());
    Ok(())
}
