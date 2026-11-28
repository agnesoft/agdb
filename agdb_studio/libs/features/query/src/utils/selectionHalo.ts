import { Mesh, MeshBasicMaterial, SphereGeometry } from "three";

/** How much bigger than its node the halo is. */
export const HALO_SCALE = 1.8;
/** How much the halo grows at the peak of its pulse. */
export const HALO_PULSE = 0.15;
/** One pulse, in milliseconds. */
export const HALO_PERIOD = 1500;
const HALO_OPACITY = 0.25;

export type SelectionHalo = {
  /** The object to add to the scene. */
  object: Mesh<SphereGeometry, MeshBasicMaterial>;
  /** Shows the halo in `color` around a node of `radius`; cheap enough for every frame. */
  show: (color: string, radius: number) => void;
  hide: () => void;
  /** Moves the halo to a node; `time` (ms) drives the pulse. */
  place: (x: number, y: number, z: number, time: number) => void;
  dispose: () => void;
};

/**
 * A see-through sphere around the selected node, so the selection shows
 * without changing the node's own colour or size. It ignores the pointer,
 * so clicks and hovers reach the node inside it.
 */
export const createSelectionHalo = (
  options: { pulse?: boolean } = {},
): SelectionHalo => {
  const pulse = options.pulse ?? true;
  const geometry = new SphereGeometry(1, 24, 16);
  const material = new MeshBasicMaterial({
    transparent: true,
    opacity: HALO_OPACITY,
    depthWrite: false,
  });
  const object = new Mesh(geometry, material);
  object.visible = false;
  object.renderOrder = 1;
  object.raycast = () => {};
  let radius = 1;

  return {
    object,
    show: (color, nodeRadius) => {
      material.color.set(color);
      radius = nodeRadius * HALO_SCALE;
      object.visible = true;
    },
    hide: () => {
      object.visible = false;
    },
    place: (x, y, z, time) => {
      object.position.set(x, y, z);
      const wave = pulse
        ? (1 - Math.cos((2 * Math.PI * time) / HALO_PERIOD)) / 2
        : 0;
      object.scale.setScalar(radius * (1 + HALO_PULSE * wave));
    },
    dispose: () => {
      geometry.dispose();
      material.dispose();
    },
  };
};
