import { describe, expect, it, vi } from "vitest";
import { Raycaster, type Intersection } from "three";
import {
  HALO_PERIOD,
  HALO_PULSE,
  HALO_SCALE,
  createSelectionHalo,
} from "./selectionHalo";

describe("createSelectionHalo", () => {
  it("starts hidden and shows in the given colour", () => {
    const halo = createSelectionHalo();
    expect(halo.object.visible).toBe(false);
    halo.show("#ff0000", 4);
    expect(halo.object.visible).toBe(true);
    expect(halo.object.material.color.getHexString()).toBe("ff0000");
    halo.hide();
    expect(halo.object.visible).toBe(false);
  });

  it("follows the node and pulses around its size", () => {
    const halo = createSelectionHalo();
    halo.show("#00ff00", 4);
    halo.place(1, 2, 3, 0);
    expect(halo.object.position.toArray()).toEqual([1, 2, 3]);
    expect(halo.object.scale.x).toBeCloseTo(4 * HALO_SCALE);
    halo.place(1, 2, 3, HALO_PERIOD / 2);
    expect(halo.object.scale.x).toBeCloseTo(4 * HALO_SCALE * (1 + HALO_PULSE));
  });

  it("keeps still without the pulse", () => {
    const halo = createSelectionHalo({ pulse: false });
    halo.show("#00ff00", 2);
    halo.place(0, 0, 0, HALO_PERIOD / 2);
    expect(halo.object.scale.x).toBeCloseTo(2 * HALO_SCALE);
  });

  it("lets the pointer through to the node inside", () => {
    const halo = createSelectionHalo();
    const hits: Intersection[] = [];
    halo.object.raycast(new Raycaster(), hits);
    expect(hits).toEqual([]);
  });

  it("frees its geometry and material", () => {
    const halo = createSelectionHalo();
    const geometry = vi.spyOn(halo.object.geometry, "dispose");
    const material = vi.spyOn(halo.object.material, "dispose");
    halo.dispose();
    expect(geometry).toHaveBeenCalled();
    expect(material).toHaveBeenCalled();
  });
});
