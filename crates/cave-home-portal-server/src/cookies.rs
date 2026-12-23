// SPDX-License-Identifier: Apache-2.0
//! The cookies in a request (RFC 6265, section 4.2).

use hyper::HeaderMap;
use hyper::header::COOKIE;

/// The values of the cookies called `name`. There may be more than one, because
/// another program on the same computer can have given the browser one of the
/// same name.
pub fn values<'a>(headers: &'a HeaderMap, name: &'a str) -> impl Iterator<Item = &'a [u8]> {
    let values = headers.get_all(COOKIE).iter();
    values
        .flat_map(|value| value.as_bytes().split(|byte| *byte == b';'))
        .filter_map(|pair| pair.trim_ascii().strip_prefix(name.as_bytes()))
        .filter_map(|rest| rest.strip_prefix(b"="))
}
