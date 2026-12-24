// SPDX-License-Identifier: Apache-2.0
//! The factory of a maker that does not exist: it gives a device the
//! certificates a real one has, with keys that are made here and thrown away
//! with the test.

use super::TestResult;
use crate::crypto::{KeyPair, PublicKey, SignatureBytes};
use crate::der::{self, item};
use crate::tlv::Value;

/// A device as it leaves the factory, and who vouches for it.
pub struct Product {
    pub maker: u16,
    pub model: u16,
    /// The certificates of the authority, of the maker and of the device.
    pub authority: Vec<u8>,
    pub middle: Vec<u8>,
    pub device: Vec<u8>,
    /// The certificate of whoever has signed the declaration.
    pub signer: Vec<u8>,
    pub declaration: Vec<u8>,
    key: KeyPair,
}

/// A name with a text, and with the numbers of a maker and a product.
fn name(text: &str, maker: Option<u16>, product: Option<u16>) -> Vec<u8> {
    let part = |object: &[u8], text: &str| {
        let object = item(der::OBJECT, &[object]);
        let text = item(der::UTF8, &[text.as_bytes()]);
        item(der::SET, &[&item(der::SEQUENCE, &[&object, &text])])
    };
    let number = |kind: u8, number: Option<u16>| {
        let object = [0x2B, 6, 1, 4, 1, 0x82, 0xA2, 0x7C, 2, kind];
        number.map_or_else(Vec::new, |number| part(&object, &format!("{number:04X}")))
    };
    let text = part(&[0x55, 4, 3], text);
    item(
        der::SEQUENCE,
        &[&text, &number(1, maker), &number(2, product)],
    )
}

fn certificate(
    (issuer, signs): (&[u8], &KeyPair),
    subject: &[u8],
    key: &PublicKey,
    is_authority: bool,
) -> TestResult<Vec<u8>> {
    let extension = |object: u8, content: &[u8]| {
        let object = item(der::OBJECT, &[&[0x55, 0x1D, object]]);
        item(der::SEQUENCE, &[&object, &item(der::BYTES, &[content])])
    };
    let is_one = if is_authority {
        &[der::BOOLEAN, 1, 0xFF][..]
    } else {
        &[]
    };
    let signed = item(
        der::SEQUENCE,
        &[
            &item(0xA0, &[&der::integer(&[2])]),
            &der::integer(&[1]),
            &der::algorithm(),
            issuer,
            &item(
                der::SEQUENCE,
                &[
                    &item(der::UTC_TIME, &[b"210101000000Z"]),
                    &item(der::LONG_TIME, &[b"99991231235959Z"]),
                ],
            ),
            subject,
            &der::public_key(key.as_bytes()),
            &item(
                0xA3,
                &[&item(
                    der::SEQUENCE,
                    &[
                        &extension(0x13, &item(der::SEQUENCE, &[is_one])),
                        &extension(0x0E, &item(der::BYTES, &[&key.short_name()])),
                    ],
                )],
            ),
        ],
    );
    let signature = der::bits(&der::signature(&signs.sign(&signed)?));
    Ok(item(
        der::SEQUENCE,
        &[&signed, &der::algorithm(), &signature],
    ))
}

/// The text that says that a product has been tested, signed by `key`.
fn declaration(maker: u16, product: u16, key: &KeyPair) -> TestResult<Vec<u8>> {
    let text = Value::structure([
        (0, Some(Value::from(1_u8))),
        (1, Some(Value::from(maker))),
        (2, Some(Value::Array(vec![Value::from(product)]))),
        (3, Some(Value::from(0x0101_u16))),
        (4, Some(Value::from("CSA00000SWC00000-01"))),
        (5, Some(Value::from(0_u8))),
        (6, Some(Value::from(0_u8))),
        (7, Some(Value::from(1_u8))),
        (8, Some(Value::from(1_u8))),
    ])
    .to_bytes();
    let digest = [0x60, 0x86, 0x48, 1, 0x65, 3, 4, 2, 1];
    let digest = item(der::SEQUENCE, &[&item(der::OBJECT, &[&digest])]);
    let object = |last: u8| {
        item(
            der::OBJECT,
            &[&[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 1, 7, last]],
        )
    };
    let signature = item(der::BYTES, &[&der::signature(&key.sign(&text)?)]);
    let signer = [
        der::integer(&[3]),
        item(0x80, &[&key.public().short_name()]),
        digest.clone(),
        der::algorithm(),
        signature,
    ]
    .concat();
    let content = item(
        der::SEQUENCE,
        &[
            &der::integer(&[3]),
            &item(der::SET, &[&digest]),
            &item(
                der::SEQUENCE,
                &[&object(1), &item(0xA0, &[&item(der::BYTES, &[&text])])],
            ),
            &item(der::SET, &[&item(der::SEQUENCE, &[&signer])]),
        ],
    );
    Ok(item(der::SEQUENCE, &[&object(2), &item(0xA0, &[&content])]))
}

impl Product {
    /// # Errors
    /// It cannot be done, and the test is over.
    pub fn new(maker: u16, product: u16) -> TestResult<Self> {
        Self::with_middle(maker, product, None, (true, false))
    }

    /// One whose maker's certificate is only for the product `middle_for`, if
    /// there is one. `may_sign` says whether the maker and the device may sign
    /// certificates of others.
    ///
    /// # Errors
    /// It cannot be done, and the test is over.
    pub fn with_middle(
        maker: u16,
        product: u16,
        middle_for: Option<u16>,
        may_sign: (bool, bool),
    ) -> TestResult<Self> {
        Self::made((maker, product), None, middle_for, may_sign)
    }

    /// The same. If there is `root_for`, the authority says that it is only for
    /// that maker.
    ///
    /// # Errors
    /// It cannot be done, and the test is over.
    pub fn made(
        (maker, product): (u16, u16),
        root_for: Option<u16>,
        middle_for: Option<u16>,
        may_sign: (bool, bool),
    ) -> TestResult<Self> {
        let [root, middle, signer, key] = std::array::from_fn(|_| KeyPair::generate());
        let root_name = name("Test Authority", root_for, None);
        let middle_name = name("Test Maker", Some(maker), middle_for);
        let signer_name = name("Test Laboratory", None, None);
        let own_name = name("Test Device", Some(maker), Some(product));
        Ok(Self {
            maker,
            model: product,
            authority: certificate((&root_name, &root), &root_name, root.public(), true)?,
            middle: certificate(
                (&root_name, &root),
                &middle_name,
                middle.public(),
                may_sign.0,
            )?,
            device: certificate((&middle_name, &middle), &own_name, key.public(), may_sign.1)?,
            signer: certificate((&signer_name, &signer), &signer_name, signer.public(), true)?,
            declaration: declaration(maker, product, &signer)?,
            key,
        })
    }

    /// What the device answers when somebody asks who it is, and its signature.
    ///
    /// # Errors
    /// It cannot be done, and the test is over.
    pub fn answer(
        &self,
        nonce: &[u8; 32],
        challenge: &[u8; 16],
    ) -> TestResult<(Vec<u8>, SignatureBytes)> {
        let elements = Value::structure([
            (1, Some(Value::Bytes(self.declaration.clone()))),
            (2, Some(Value::Bytes(nonce.to_vec()))),
            (3, Some(Value::from(0_u32))),
        ])
        .to_bytes();
        let signature = self.sign(&elements, challenge)?;
        Ok((elements, signature))
    }

    /// Sign `elements` for the session that has `challenge`.
    ///
    /// # Errors
    /// It cannot be done, and the test is over.
    pub fn sign(&self, elements: &[u8], challenge: &[u8; 16]) -> TestResult<SignatureBytes> {
        Ok(self.key.sign(&[elements, challenge].concat())?)
    }
}
