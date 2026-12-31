// SPDX-License-Identifier: Apache-2.0
//
// Plays every frame of frames.txt through the original, node-zwave-js (MIT),
// and writes what it reads in it, and how it would send the same command
// itself, to recorded.jsonl. tests/like_the_original.rs compares both with
// this crate.
//
// With a new release of the original: change the version in package.json, then
//   npm install && node record.mjs
// and with the versions of package-lock.json, as they are:
//   npm ci && node record.mjs
import { readFileSync, writeFileSync } from "node:fs";
import { CommandClass } from "@zwave-js/cc";
import { Bytes } from "@zwave-js/shared";

const here = new URL(".", import.meta.url);
const context = {
  homeId: 0xc0ffee00,
  ownNodeId: 1,
  sourceNodeId: 2,
  frameType: "singlecast",
  getHighestSecurityClass: () => undefined,
  hasSecurityClass: () => false,
  setSecurityClass: () => {},
  getDeviceConfig: () => undefined,
  // The newest version of every class.
  getSupportedCCVersion: () => 0,
};
// What belongs to the library and not to the command.
const own = new Set([
  "nodeId", "ccId", "ccCommand", "payload", "endpointIndex", "_frameType", "_ccName",
  "encapsulationFlags", "encapsulatingCC", "allowUnexpectedResponse", "valueFormat",
]);
const plain = (_, value) =>
  value instanceof Uint8Array ? Array.from(value) : value;

const lines = [];
for (const line of readFileSync(new URL("frames.txt", here), "utf8").split("\n")) {
  const frame = line.replace(/#.*/, "").replaceAll(" ", "");
  if (!frame) continue;
  const command = await CommandClass.parse(Bytes.from(frame, "hex"), context);
  const name = command.constructor.name;
  if (name === "InvalidCC") {
    lines.push(JSON.stringify({ frame, refused: true }));
    continue;
  }
  const fields = Object.fromEntries(
    Object.entries(command).filter(([key, value]) => !own.has(key) && value !== undefined),
  );
  const again = Bytes.view(await command.serialize(context)).toString("hex");
  lines.push(JSON.stringify({ frame, name, fields, again }, plain));
}
writeFileSync(new URL("recorded.jsonl", here), lines.join("\n") + "\n");
console.log(`${lines.length} frames`);
