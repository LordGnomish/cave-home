// SPDX-License-Identifier: Apache-2.0
//
// Lets the original, node-zwave-js (MIT), derive its keys and encrypt a few
// commands, and writes them to security.json. src/security/ compares both with
// this crate. The keys are those that RFC 7748, section 6.1, and RFC 4493,
// section 4, print as examples.
//
//   npm install --no-package-lock && node security.mjs
import { createHash } from "node:crypto";
import { writeFileSync } from "node:fs";
import {
  Security2CCMessageEncapsulation,
  SecurityCCCommandEncapsulation,
  BinarySwitchCCSet,
  BasicCCSet,
} from "@zwave-js/cc";
import {
  SecurityClass,
  SecurityManager,
  SecurityManager2,
  authHomeIdFromDSK,
  computePRK,
  deriveNetworkKeys,
  deriveTempKeys,
  dskFromString,
  dskToString,
  nwiHomeIdFromDSK,
  parseQRCodeString,
  SPANState,
} from "@zwave-js/core";
import { Bytes } from "@zwave-js/shared";

const hex = (octets) => Bytes.view(octets).toString("hex");
const from = (text) => Bytes.from(text, "hex");

const home = from("8520f0098930a754748b7ddcb43ef75a0dbf3a0d26381af4eba4a98eaa9b4e6a");
const device = from("de9edb7d7b7dc1b4d35b61c2ece435373f8343c85b78674dadfc7e146f882b4f");
const shared = from("4a5d9d5ba4ce2de1728e3bf480350f25e07e21c947d19e3376f09b3c1e161742");
const key = from("2b7e151628aed2a6abf7158809cf4f3c");
const HOME_ID = 0xc0ffee01;

const temporary = await deriveTempKeys(await computePRK(shared, home, device));
const network = await deriveNetworkKeys(key);

// Security 2: the home is node 1, the device node 5.
const manager = async () => {
  const manager = await SecurityManager2.create();
  await manager.setKey(SecurityClass.S2_AccessControl, key);
  return manager;
};
const managers = { 1: await manager(), 5: await manager() };
const context = (own) => ({
  homeId: HOME_ID,
  ownNodeId: own,
  securityManager2: managers[own],
  securityManager: legacy[own],
  getHighestSecurityClass: () => SecurityClass.S2_AccessControl,
  getSupportedCCVersion: () => 0,
  getDeviceConfig: () => undefined,
});
const legacy = {};
const two = [];
const say = async (own, to, level) => {
  const command = new Security2CCMessageEncapsulation({
    nodeId: to,
    securityClass: SecurityClass.S2_AccessControl,
    encapsulated: new BinarySwitchCCSet({ nodeId: to, targetValue: level }),
  });
  const plain = hex(await command.encapsulated.serialize(context(own)));
  const sealed = hex(await command.serialize(context(own)));
  two.push({ from: own, plain, sealed });
};
// Each says to the other that it has no nonce, and is given one.
const receiver = await managers[5].generateNonce(1);
managers[1].storeRemoteEI(5, receiver);
await say(1, 5, true);
const sender = from(two[0].sealed).subarray(6, 22);
// What the device does when it reads the first one.
await managers[5].initializeSPAN(1, SecurityClass.S2_AccessControl, sender, receiver);
await managers[5].nextNonce(1);
await say(5, 1, false);
await managers[1].nextNonce(5);
await say(1, 5, false);
if (managers[1].getSPANState(5).type !== SPANState.SPAN) throw new Error("no SPAN");

// Security 0.
const zero = [];
for (const [own, to] of [[1, 5], [5, 1]]) {
  legacy[own] = new SecurityManager({ networkKey: key, ownNodeId: own, nonceTimeout: 1000 });
  const command = new SecurityCCCommandEncapsulation({
    nodeId: to,
    encapsulated: new BasicCCSet({ nodeId: to, targetValue: 99 }),
  });
  command.nonce = Bytes.from([own, 2, 3, 4, 5, 6, 7, 8]);
  const sealed = hex(await command.serialize(context(own)));
  zero.push({ from: own, nonce: hex(command.nonce), plain: "200163", sealed });
}

const label = dskToString(device.subarray(0, 16));
// The square on a label: SmartStart, wants the keys for locks and for the rest
// with a number, is a door lock (0x40, 0x03) of nobody.
const digits = (number, length) => String(number).padStart(length, "0");
const square = ["1", "0"].map((version) => {
  const body =
    digits(0b110, 3) + label.replaceAll("-", "") +
    "0010" + digits(0x4003, 5) + digits(0x0300, 5) +
    "0220" + digits(1, 5) + digits(2, 5) + digits(3, 5) + digits(4, 5);
  const check = createHash("sha1").update(body).digest().readUInt16BE(0);
  return `90${digits(version, 2)}${digits(check, 5)}${body}`;
});
for (const text of square) {
  const read = await parseQRCodeString(text);
  if (read.dsk !== label || read.requestedSecurityClasses.length !== 2) throw new Error(text);
}
writeFileSync(
  new URL("security.json", import.meta.url),
  JSON.stringify(
    {
      home: hex(home),
      device: hex(device),
      shared: hex(shared),
      temporary: {
        ccm: hex(temporary.tempKeyCCM),
        personal: hex(temporary.tempPersonalizationString),
      },
      key: hex(key),
      network: { ccm: hex(network.keyCCM), personal: hex(network.personalizationString) },
      two: { receiver: hex(receiver), messages: two },
      zero,
      label: {
        text: label,
        smart: square[0],
        simple: square[1],
        asking: hex(nwiHomeIdFromDSK(dskFromString(label))),
        joining: hex(authHomeIdFromDSK(dskFromString(label))),
      },
    },
    null,
    2,
  ) + "\n",
);
