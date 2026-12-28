import assert from "node:assert/strict";
import fs from "node:fs";
import test from "node:test";
import ts from "typescript";
import jsQR from "jsqr";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { QRCodeSVG } from "qrcode.react";

const { outputText } = ts.transpileModule(fs.readFileSync("src/lib/pairingQr.ts", "utf8"), {
  compilerOptions: { module: ts.ModuleKind.ESNext, target: ts.ScriptTarget.ES2022 },
});
const { pairingQr, matchesPairingQr } = await import("data:text/javascript," + encodeURIComponent(outputText));
const sender = { sessionId: "0123456789abcdef0123456789abcdef", direction: "outgoing", code: "018231" };
const peer = { ...sender, direction: "incoming" };

test("pairing QR is valid only for the other role in the same handshake", () => {
  const code = pairingQr(sender);
  assert.ok(matchesPairingQr(peer, code));
  assert.ok(matchesPairingQr(sender, pairingQr(peer)));
  assert.ok(!matchesPairingQr(sender, code));
  assert.ok(!matchesPairingQr({ ...peer, sessionId: "stale" }, code));
  assert.ok(!matchesPairingQr({ ...peer, code: "018232" }, code));
  assert.ok(!matchesPairingQr(peer, "https://example.com"));
});

test("the displayed SVG decodes to a matching session", () => {
  const svg = renderToStaticMarkup(createElement(QRCodeSVG, {
    value: pairingQr(sender), level: "M", marginSize: 4, size: 180,
  }));
  // Render the SVG's horizontal dark runs onto a white RGBA grid without a DOM.
  const scale = 5;
  const side = Number(svg.match(/viewBox="0 0 (\d+)/)[1]) * scale;
  const pixels = new Uint8ClampedArray(side * side * 4).fill(255);
  for (const [, x, y, length] of svg.matchAll(/M(\d+)[, ](\d+) ?h(\d+)v1H/g)) {
    for (let row = y * scale; row < y * scale + scale; row++) {
      for (let col = x * scale; col < x * scale + length * scale; col++) {
        const i = 4 * (row * side + col);
        pixels.fill(0, i, i + 3);
      }
    }
  }
  assert.ok(matchesPairingQr(peer, jsQR(pixels, side, side).data));
});
