import { describe, expect, it } from "vitest";
import type { UsbDevice, UsbScan } from "../ipc/types";
import { diagnose, diagnosticsText, udevInstallCommand } from "./connectdialog";

const RULE = `# comment
ACTION!="add|change", GOTO="x"
ATTR{idVendor}=="04b4", ATTR{idProduct}=="6022", TAG+="uaccess"
ATTR{idVendor}=="04b5", ATTR{idProduct}=="6022", TAG+="uaccess"
LABEL="x"
`;

const dev = (id: string, kind: UsbDevice["kind"], accessible = true): UsbDevice => ({ bus: "1", address: 3, id, kind, accessible, manufacturer: null, product: null, serial: null });
const scan = (devices: UsbDevice[], udevRule: string | null = "/usr/lib/udev/rules.d/60-hantek6022.rules"): UsbScan => ({ devices, udevRule, udevRuleText: RULE, lastError: null, searching: true });

describe("no-scope dialog", () => {
  it("builds a udev install command from the rule's match lines only", () => {
    const cmd = udevInstallCommand(RULE);
    expect(cmd).toContain("sudo tee /etc/udev/rules.d/60-hantek6022.rules");
    expect(cmd).toContain('ATTR{idVendor}=="04b5"');
    expect(cmd).not.toContain("# comment");
    expect(cmd).not.toContain("GOTO");
    expect(cmd).toContain("udevadm trigger");
  });

  it("says when nothing like the scope is plugged in", () => {
    const d = diagnose(scan([dev("046d:c52b", "other")]));
    expect(d.map((x) => x.level)).toEqual(["ok", "warn"]);
    expect(d[1]?.text).toMatch(/No Hantek 6022BE/);
  });

  it("blames permissions when the scope is there but cannot be opened", () => {
    const d = diagnose(scan([dev("04b4:6022", "scope-no-firmware", false)], null));
    expect(d[0]).toMatchObject({ level: "error" });
    expect(d[0]?.text).toMatch(/not allowed/);
    expect(d.some((x) => /udev rule is not installed/.test(x.text))).toBe(true);
    expect(d.some((x) => /No Hantek/.test(x.text))).toBe(false);
  });

  it("points at another program's firmware, and at FX2 clones", () => {
    expect(diagnose(scan([dev("1d50:608e", "scope-other-firmware")]))[0]?.text).toMatch(/another program/);
    expect(diagnose(scan([dev("04b4:8613", "fx2")])).some((x) => /Cypress FX2/.test(x.text))).toBe(true);
  });

  it("writes a plain-text report", () => {
    const t = diagnosticsText({ ...scan([dev("04b4:6022", "scope-no-firmware", false)]), lastError: "permission denied" });
    expect(t).toContain("Last error: permission denied");
    expect(t).toContain("04b4:6022");
    expect(t).toContain("no access");
  });
});
