<script lang="ts" setup>
import ForceGraph3D, { type ForceGraph3DInstance } from "3d-force-graph";
import { EventDispatcher } from "three";
import { onMounted, onUnmounted, ref, useId, watch } from "vue";
import { onPrepareForPrint } from "@agdb-studio/common/src/composables/print/print";
import PinnedCard from "./PinnedCard.vue";
import type { GraphNode, GraphLink, GraphData } from "../../composables/types";
import { useGraphActions } from "../../composables/graphActions";
import { carryOverLayout } from "../../utils/graphLayout";
import {
  GRAPH_THEME_FALLBACK,
  NODE_RADIUS,
  computeHighlight,
  computeLinkCurvatures,
  emptyHighlightState,
  getLinkColor,
  getLinkWidth,
  getNodeColor,
  linkTooltip,
  nodeRadius,
  nodeTooltip,
  nodeVal,
  readGraphTheme,
  type GraphTheme,
  type HighlightState,
} from "../../utils/graphStyle";
import { resolveColor } from "../../utils/graphColorRules";
import {
  createLinkGradientMaterials,
  GRADIENT_MAX_LINKS,
} from "../../utils/linkGradient";
import {
  createSelectionHalo,
  type SelectionHalo,
} from "../../utils/selectionHalo";

/**
 * 3d-force-graph uses generic node/link objects internally.
 * These helpers cast to our typed variants to avoid repeated `as unknown as` chains.
 */
/* v8 ignore next 2 -- @preserve */
const asGraphNode = (node: object): GraphNode => node as GraphNode;
const asGraphLink = (link: object): GraphLink => link as unknown as GraphLink;

const { compact = false } = defineProps<{
  /** In a small box (a dashboard widget): no minimum height. */
  compact?: boolean;
}>();

const graphContainer = ref<HTMLElement | null>(null);

const injectedActions = useGraphActions();
if (!injectedActions) {
  // Fail loudly: a private instance would not be connected to the results UI.
  throw new Error("QueryGraph must be rendered inside QueryResults");
}
const actions = injectedActions;
const { graphData } = actions;

let theme: GraphTheme = GRAPH_THEME_FALLBACK;
let highlight: HighlightState = emptyHighlightState();
let curvatures = new Map<number, number>();
let currentLinks: GraphLink[] = [];

const isHovering = ref(false);

let graphInstance: ForceGraph3DInstance | undefined;
let zoomTimer: ReturnType<typeof setTimeout> | undefined;
let themeObserver: MutationObserver | undefined;
let resizeObserver: ResizeObserver | undefined;

const pulse = !window.matchMedia?.("(prefers-reduced-motion: reduce)")?.matches;
/** Marks the selected node around it, keeping its colour. */
const selectionHalo = createSelectionHalo({ pulse });
/** Marks the node an edge is being added from, still while the edge is added. */
const sourceHalo = createSelectionHalo({ pulse: false });

/* v8 ignore start -- @preserve: accessors are invoked by the WebGL renderer */
/** The colour a colour rule gives the element, if any. */
const customColor = (element: GraphNode | GraphLink): string | undefined => {
  const color = actions.colorOf(element);
  return color && resolveColor(theme.palette, theme.ramps, color);
};
const nodeColor = (node: object) =>
  getNodeColor(
    asGraphNode(node),
    highlight,
    theme,
    customColor(asGraphNode(node)),
    actions.colorLegend.value.length > 0,
  );
const linkColor = (link: object) =>
  getLinkColor(
    asGraphLink(link),
    highlight,
    theme,
    customColor(asGraphLink(link)),
  );
/** Links darken towards their source so the direction reads at a glance. */
const LINK_OPACITY = 0.85;
const gradients = createLinkGradientMaterials(LINK_OPACITY);
const linkMaterial = (link: object) =>
  currentLinks.length > GRADIENT_MAX_LINKS
    ? null
    : gradients.material(linkColor(link), linkCurvature(link) !== 0);
const linkWidth = (link: object) =>
  getLinkWidth(asGraphLink(link), highlight, actions.sizeOf(asGraphLink(link)));
const nodeSize = (node: object) => nodeVal(actions.sizeOf(asGraphNode(node)));
const linkCurvature = (link: object) =>
  curvatures.get(asGraphLink(link).id) ?? 0;
/** The selected edge keeps particles running, so it shows without its colour changing. */
const linkParticles = (link: object) => {
  const id = asGraphLink(link).id;
  if (id === highlight.selectedId) return 4;
  return id === highlight.hoveredLinkId ? 3 : 0;
};
const linkParticleColor = (link: object) =>
  asGraphLink(link).id === highlight.selectedId
    ? theme.selected
    : linkColor(link);
/** The library's particle speed; reduced motion keeps the selected edge's still. */
const PARTICLE_SPEED = 0.01;
const linkParticleSpeed = (link: object) =>
  !pulse && asGraphLink(link).id === highlight.selectedId ? 0 : PARTICLE_SPEED;
/** Wider than the selected edge itself, so its particles show around it. */
const linkParticleWidth = (link: object) =>
  asGraphLink(link).id === highlight.selectedId ? linkWidth(link) + 2 : 2;
/* v8 ignore stop -- @preserve */

/** Re-applies the style accessors so the renderer picks up the new state. */
const restyle = () => {
  if (!graphInstance) return;
  graphInstance
    .nodeVal(nodeSize)
    .nodeColor(nodeColor)
    .linkColor(linkColor)
    .linkMaterial(linkMaterial)
    .linkWidth(linkWidth)
    .linkDirectionalArrowColor(linkColor)
    .linkDirectionalParticles(linkParticles)
    .linkDirectionalParticleColor(linkParticleColor)
    .linkDirectionalParticleWidth(linkParticleWidth)
    .linkDirectionalParticleSpeed(linkParticleSpeed);
};

const setHighlight = (hovered: { node?: GraphNode; link?: GraphLink }) => {
  highlight = {
    ...highlight,
    hoveredNodeId: hovered.node?.id,
    hoveredLinkId: hovered.link?.id,
    ...computeHighlight(hovered, currentLinks),
  };
  isHovering.value = !!(hovered.node || hovered.link);
  restyle();
};

const onNodeHover = (node: object | null) => {
  setHighlight({ node: node ? asGraphNode(node) : undefined });
};

const onLinkHover = (link: object | null) => {
  setHighlight({ link: link ? asGraphLink(link) : undefined });
};

const onNodeClick = (node: object, event?: MouseEvent) => {
  actions.clickNode(asGraphNode(node), { pin: !!event?.shiftKey });
};

const onNodeRightClick = (node: object, event: MouseEvent) => {
  event.preventDefault?.();
  actions.openMenu(asGraphNode(node), event.clientX, event.clientY);
};

const onLinkClick = (link: object, event?: MouseEvent) => {
  actions.closeMenu();
  if (event?.shiftKey) {
    actions.togglePin(asGraphLink(link));
    return;
  }
  actions.viewElement(asGraphLink(link));
};

const onLinkRightClick = (link: object, event: MouseEvent) => {
  event.preventDefault?.();
  actions.openMenu(asGraphLink(link), event.clientX, event.clientY);
};

const onBackgroundClick = () => {
  actions.dismiss();
};

const onBackgroundRightClick = () => {
  actions.closeMenu();
};

const applyTheme = () => {
  if (!graphContainer.value || !graphInstance) return;
  theme = readGraphTheme(graphContainer.value);
  actions.paletteSize.value = theme.palette.length;
  graphInstance.backgroundColor(theme.background);
  restyle();
};

/** The nodes passed to the graph last; 3d-force-graph keeps their layout on them. */
let shownNodes: GraphNode[] = [];

const setData = (data: GraphData) => {
  shownNodes = data.nodes;
  currentLinks = data.links;
  curvatures = computeLinkCurvatures(data.links);
  highlight = {
    ...emptyHighlightState(),
    selectedId: highlight.selectedId,
    pendingSourceId: highlight.pendingSourceId,
  };
  isHovering.value = false;
};

/** Padding (px) kept around the graph when zooming to fit. */
const FIT_PADDING = 40;
let fitOnEngineStop = false;
/** The user zoomed or moved the view: a resize then keeps it as it is. */
let viewMoved = false;
let resizeFitTimer: ReturnType<typeof setTimeout> | undefined;
/** A resize settles (e.g. dragging a widget's size) before the graph fits it. */
const RESIZE_FIT_MS = 150;

/**
 * Zooms to fit shortly after new data arrives and once more when the layout
 * simulation has settled, so nodes that drifted are not cut off.
 */
const scheduleZoomToFit = () => {
  clearTimeout(zoomTimer);
  viewMoved = false;
  fitOnEngineStop = true;
  // New data lays out again: a print waits for it.
  settled = false;
  zoomTimer = setTimeout(() => graphInstance?.zoomToFit(400), 300);
};

/** How long the graph is given to lay out before it is printed anyway. */
const PRINT_LAYOUT_MS = 2000;
const FIT_MS = 400;
/** The layout has settled (and the graph fitted the view) since mounting. */
let settled = false;
let onSettled: (() => void) | undefined;
const markSettled = () => {
  settled = true;
  onSettled?.();
};

const onEngineStop = () => {
  if (!fitOnEngineStop) {
    markSettled();
    return;
  }
  fitOnEngineStop = false;
  graphInstance?.zoomToFit(FIT_MS, FIT_PADDING);
  setTimeout(markSettled, FIT_MS);
};

/**
 * A picture of the graph for printouts: a WebGL canvas does not print. It is
 * drawn in a 2D canvas at once, as the browser's own print (Ctrl+P) lays the
 * page out in the same task, before the component would update.
 */
const picture = ref<HTMLCanvasElement | null>(null);
/** Marks a picture that is taken (shown in printouts instead of the graph). */
const TAKEN_ATTRIBUTE = "data-taken";

const takePicture = () => {
  /* v8 ignore next -- @preserve: the graph and the picture are set up on mount */
  if (!graphInstance || !picture.value) return;
  const renderer = graphInstance.renderer();
  // The canvas keeps no frame after it is shown: draw one to read it.
  renderer.render(graphInstance.scene(), graphInstance.camera());
  const source = renderer.domElement;
  picture.value.width = source.width;
  picture.value.height = source.height;
  picture.value.getContext("2d")?.drawImage(source, 0, 0);
  picture.value.setAttribute(TAKEN_ATTRIBUTE, "");
};

const pictureTaken = () => !!picture.value?.hasAttribute(TAKEN_ATTRIBUTE);

const clearPicture = () => {
  /* v8 ignore next -- @preserve: the picture is set up on mount */
  if (!picture.value) return;
  picture.value.removeAttribute(TAKEN_ATTRIBUTE);
  // Frees the picture's memory.
  picture.value.width = 0;
  picture.value.height = 0;
};

const waitForLayout = () =>
  settled
    ? Promise.resolve()
    : new Promise<void>((resolve) => {
        const timer = setTimeout(resolve, PRINT_LAYOUT_MS);
        onSettled = () => {
          clearTimeout(timer);
          resolve();
        };
      });

const nextFrame = () =>
  new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));

/** Where the camera looks: the point its controls turn around. */
const cameraTarget = (controls: object) => {
  const target = "target" in controls ? controls.target : undefined;
  return isPositioned(target)
    ? { x: target.x ?? 0, y: target.y ?? 0, z: target.z ?? 0 }
    : undefined;
};

/** How much one zoom button press moves the camera closer or away. */
const ZOOM_STEP = 1.5;
const ZOOM_MS = 250;

/** Moves the camera towards (factor < 1) or away from what it looks at. */
const zoomBy = (factor: number) => {
  /* v8 ignore next -- @preserve: the graph is set up on mount */
  if (!graphInstance) return;
  viewMoved = true;
  const position = graphInstance.cameraPosition();
  const lookAt = cameraTarget(graphInstance.controls()) ?? { x: 0, y: 0, z: 0 };
  const along = (axis: "x" | "y" | "z") =>
    lookAt[axis] + ((position[axis] ?? 0) - lookAt[axis]) * factor;
  graphInstance.cameraPosition(
    { x: along("x"), y: along("y"), z: along("z") },
    lookAt,
    ZOOM_MS,
  );
};
const zoomIn = () => zoomBy(1 / ZOOM_STEP);
const zoomOut = () => zoomBy(ZOOM_STEP);
const fitView = () => {
  viewMoved = false;
  graphInstance?.zoomToFit(FIT_MS, FIT_PADDING);
};

/**
 * Before a print button prints: the picture in the print colours, fitted to
 * the print width (the view on screen comes back after it).
 */
const prepareForPrint = async () => {
  await waitForLayout();
  /* v8 ignore next -- @preserve: the graph is set up on mount */
  if (!graphInstance) return;
  const position = graphInstance.cameraPosition();
  const lookAt = cameraTarget(graphInstance.controls());
  graphInstance.zoomToFit(0, FIT_PADDING);
  applyTheme();
  // The library draws the new colours on a later frame.
  await nextFrame();
  await nextFrame();
  takePicture();
  graphInstance?.cameraPosition(position, lookAt, 0);
};

/**
 * The browser's own print (Ctrl+P) gets a picture as the graph is, on the
 * print background: the renderer takes it at once (the library would draw it
 * on a later frame, as it does the other colours).
 */
const onBeforePrint = () => {
  /* v8 ignore next -- @preserve: the graph is set up on mount */
  if (pictureTaken() || !graphInstance) return;
  applyTheme();
  graphInstance.renderer().setClearColor(theme.background);
  takePicture();
};

const onAfterPrint = () => {
  clearPicture();
  // Once the print colours are gone (later in this event), as before.
  setTimeout(applyTheme);
};
let stopPrintPreparing: (() => void) | undefined;

type Point = { x: number; y: number };
type Positioned = { x?: number; y?: number; z?: number };
/** The library adds coordinates to the node objects it lays out. */
const isPositioned = (value: unknown): value is Positioned =>
  typeof value === "object" && value !== null;

const shownNode = (id: number) => shownNodes.find((n) => n.id === id);

/** Where the layout has put a node, once it has. */
const nodePosition = (id: number): Positioned | undefined => {
  const node: unknown = shownNode(id);
  return isPositioned(node) ? node : undefined;
};

/**
 * Keeps a halo on a node; true while it needs the next frame: the node is
 * shown but not laid out yet, or the halo pulses. Otherwise layout ticks
 * move it along.
 */
const placeHalo = (
  halo: SelectionHalo,
  id: number | undefined,
  color: string,
  time: number,
  pulsing: boolean,
): boolean => {
  const node = id !== undefined && id > 0 ? shownNode(id) : undefined;
  if (!isPositioned(node) || node.x === undefined) {
    halo.hide();
    return node !== undefined;
  }
  halo.show(color, nodeRadius(actions.sizeOf(node)));
  halo.place(node.x, node.y ?? 0, node.z ?? 0, time);
  return pulsing;
};

/** Places both halos; true while either needs the next frame. */
const placeHalos = (time: number): boolean => {
  const sourceId = actions.pendingEdgeSourceId.value;
  const selectedId = actions.selectedId.value;
  const source = placeHalo(sourceHalo, sourceId, theme.edgeAccent, time, false);
  // One halo per node: the source's marks it while an edge is added.
  const selected = placeHalo(
    selectionHalo,
    selectedId === sourceId ? undefined : selectedId,
    theme.selected,
    time,
    pulse,
  );
  return source || selected;
};

/** Screen position (px, relative to the graph) of a node or an edge's middle. */
const elementPoint = (id: number): Point | undefined => {
  /* v8 ignore if -- @preserve */
  if (!graphInstance) return undefined;
  let position: Positioned | undefined;
  if (id > 0) {
    position = nodePosition(id);
  } else {
    const link = currentLinks.find((l) => l.id === id);
    // The library replaces the endpoint ids with the node objects.
    const from: unknown = link?.source;
    const to: unknown = link?.target;
    if (isPositioned(from) && isPositioned(to)) {
      position = {
        x: ((from.x ?? 0) + (to.x ?? 0)) / 2,
        y: ((from.y ?? 0) + (to.y ?? 0)) / 2,
        z: ((from.z ?? 0) + (to.z ?? 0)) / 2,
      };
    }
  }
  if (position?.x === undefined) return undefined;
  return graphInstance.graph2ScreenCoords(
    position.x,
    position.y ?? 0,
    position.z ?? 0,
  );
};

/** Where pinned elements are on screen; cards are drawn next to them. */
const pinAnchors = ref<Record<number, Point>>({});
/** Card position relative to its element, changed by dragging (kept with the pin). */
const DEFAULT_CARD_OFFSET: Point = { x: 18, y: -18 };
const cardOffset = (id: number): Point =>
  actions.cardOffset(id) ?? DEFAULT_CARD_OFFSET;

const samePoints = (a: Record<number, Point>, b: Record<number, Point>) => {
  const keys = Object.keys(a);
  return (
    keys.length === Object.keys(b).length &&
    keys.every((key) => {
      const p = a[Number(key)];
      const q = b[Number(key)];
      return !!p && !!q && p.x === q.x && p.y === q.y;
    })
  );
};

/** The line drawn from the add-edge source to the pointer (or target). */
const rubberBand = ref<{ from: Point; to: Point; snapped: boolean }>();
let pointer: Point | undefined;
const markerId = `graph-arrow-${useId()}`;

let frame: number | undefined;

/** Follows the layout and camera each frame while anything is attached. */
const track = (time = 0) => {
  frame = undefined;
  const following = placeHalos(time);
  const anchors: Record<number, Point> = {};
  for (const id of actions.pinnedIds.value) {
    const point = elementPoint(id);
    if (point) anchors[id] = point;
  }
  // Re-render the cards only when something moved.
  if (!samePoints(anchors, pinAnchors.value)) pinAnchors.value = anchors;

  const sourceId = actions.pendingEdgeSourceId.value;
  const from = sourceId === undefined ? undefined : elementPoint(sourceId);
  const targetId = highlight.hoveredNodeId;
  const target =
    targetId !== undefined && targetId !== sourceId
      ? elementPoint(targetId)
      : undefined;
  const to = target ?? pointer;
  rubberBand.value = from && to ? { from, to, snapped: !!target } : undefined;

  if (actions.pinnedIds.value.length || sourceId !== undefined || following) {
    frame = requestAnimationFrame(track);
  }
};

const startTracking = () => {
  if (frame === undefined) frame = requestAnimationFrame(track);
};

watch(
  () => [
    actions.pinnedIds.value.length,
    actions.pendingEdgeSourceId.value,
    actions.selectedId.value,
  ],
  () => startTracking(),
);

const onPointerMove = (event: PointerEvent) => {
  const rect = graphContainer.value?.getBoundingClientRect();
  /* v8 ignore if -- @preserve */
  if (!rect) return;
  pointer = { x: event.clientX - rect.left, y: event.clientY - rect.top };
};

const onPointerLeave = () => {
  pointer = undefined;
};

/** Ends a card drag still in progress, e.g. on unmount. */
let stopCardDrag: (() => void) | undefined;

/** Drags a pinned card; the offset to its element is kept afterwards. */
const startCardDrag = (id: number, event: PointerEvent) => {
  stopCardDrag?.();
  const start = { x: event.clientX, y: event.clientY };
  const startOffset = cardOffset(id);
  const move = (e: PointerEvent) => {
    actions.setCardOffset(id, {
      x: startOffset.x + e.clientX - start.x,
      y: startOffset.y + e.clientY - start.y,
    });
  };
  const stop = () => {
    window.removeEventListener("pointermove", move);
    window.removeEventListener("pointerup", stop);
    window.removeEventListener("pointercancel", stop);
    stopCardDrag = undefined;
  };
  window.addEventListener("pointermove", move);
  window.addEventListener("pointerup", stop);
  window.addEventListener("pointercancel", stop);
  stopCardDrag = stop;
};

/** Briefly sends particles along a newly created edge to show its direction. */
const animateNewEdge = (edgeId: number) => {
  // The library keeps (and animates) the same link objects it was given.
  const link = currentLinks.find((l) => l.id === edgeId);
  if (!link || !graphInstance) return false;
  for (const delay of [0, 250, 500]) {
    setTimeout(() => graphInstance?.emitParticle(link), delay);
  }
  return true;
};

let edgeToAnimate: number | undefined;
watch(
  () => actions.lastAddedEdgeId.value,
  (edgeId) => {
    edgeToAnimate = edgeId;
    if (edgeId !== undefined && animateNewEdge(edgeId)) {
      edgeToAnimate = undefined;
    }
  },
);

onMounted(() => {
  /* v8 ignore else -- @preserve */
  if (graphContainer.value) {
    // Keep the selection when the graph is re-mounted (e.g. after the table view).
    highlight.selectedId = actions.selectedId.value;
    highlight.pendingSourceId = actions.pendingEdgeSourceId.value;
    setData(graphData.value);
    theme = readGraphTheme(graphContainer.value);
    actions.paletteSize.value = theme.palette.length;
    // Measure before the library inserts its (window sized) canvas.
    const { clientWidth, clientHeight } = graphContainer.value;

    graphInstance = new ForceGraph3D(graphContainer.value)
      .graphData(graphData.value)
      .backgroundColor(theme.background)
      .nodeRelSize(NODE_RADIUS)
      .nodeOpacity(0.95)
      .nodeVal(nodeSize)
      .nodeColor(nodeColor)
      .nodeLabel((node) =>
        nodeTooltip(actions.describeElement(asGraphNode(node))),
      )
      .linkOpacity(LINK_OPACITY)
      .linkColor(linkColor)
      .linkMaterial(linkMaterial)
      .linkWidth(linkWidth)
      .linkCurvature(linkCurvature)
      .linkDirectionalArrowLength(6)
      .linkDirectionalArrowRelPos(1)
      .linkDirectionalArrowColor(linkColor)
      .linkDirectionalParticles(linkParticles)
      .linkDirectionalParticleColor(linkParticleColor)
      .linkDirectionalParticleWidth(linkParticleWidth)
      .linkDirectionalParticleSpeed(linkParticleSpeed)
      .linkLabel((link) =>
        linkTooltip(actions.describeElement(asGraphLink(link))),
      )
      .onNodeHover(onNodeHover)
      .onLinkHover(onLinkHover)
      .onNodeClick(onNodeClick)
      .onNodeRightClick(onNodeRightClick)
      .onLinkClick(onLinkClick)
      .onLinkRightClick(onLinkRightClick)
      .onBackgroundClick(onBackgroundClick)
      .onBackgroundRightClick(onBackgroundRightClick)
      .onEngineStop(onEngineStop)
      // Halos follow their nodes as the layout moves them.
      .onEngineTick(startTracking)
      .height(clientHeight)
      .width(clientWidth);
    graphInstance.scene().add(selectionHalo.object, sourceHalo.object);
    // Dragging, scrolling or pinching the view.
    const controls = graphInstance.controls();
    if (controls instanceof EventDispatcher) {
      controls.addEventListener("start", () => {
        viewMoved = true;
      });
    }

    // Follow container size changes (window resize, layout changes).
    if (typeof ResizeObserver !== "undefined") {
      resizeObserver = new ResizeObserver(([entry]) => {
        if (!entry || !graphInstance) return;
        const { width, height } = entry.contentRect;
        if (width <= 0 || height <= 0) return;
        graphInstance.width(width).height(height);
        // The graph keeps fitting a box that grows or shrinks.
        if (viewMoved) return;
        clearTimeout(resizeFitTimer);
        resizeFitTimer = setTimeout(
          () => graphInstance?.zoomToFit(0, FIT_PADDING),
          RESIZE_FIT_MS,
        );
      });
      resizeObserver.observe(graphContainer.value);
    }

    // Recolor the graph when the theme changes (see the theme composable).
    themeObserver = new MutationObserver(applyTheme);
    themeObserver.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ["data-theme"],
    });

    if (graphData.value.nodes.length > 0) scheduleZoomToFit();
    else settled = true;
    startTracking();

    stopPrintPreparing = onPrepareForPrint(
      prepareForPrint,
      () => graphContainer.value,
    );
    window.addEventListener("beforeprint", onBeforePrint);
    window.addEventListener("afterprint", onAfterPrint);
  }
});

watch(graphData, (newData) => {
  /* v8 ignore next -- @preserve */
  if (graphInstance) {
    // Elements are rebuilt on every change (e.g. after editing a value), so
    // keep the existing layout and only settle and refit when nodes are added.
    const added = carryOverLayout(shownNodes, newData.nodes);
    setData(newData);
    graphInstance.graphData(newData);
    restyle();
    // The new edge arrives with the refreshed data.
    if (edgeToAnimate !== undefined && animateNewEdge(edgeToAnimate)) {
      edgeToAnimate = undefined;
    }
    if (added) {
      clearTimeout(zoomTimer);
      graphInstance.d3ReheatSimulation();
      scheduleZoomToFit();
    }
  }
});

// Colour or size rules changed, or the elements they apply to.
watch(
  () => [actions.colorResolver.value, actions.sizeResolver.value],
  () => restyle(),
);

watch(
  () => [actions.selectedId.value, actions.pendingEdgeSourceId.value],
  ([selectedId, pendingSourceId]) => {
    highlight = { ...highlight, selectedId, pendingSourceId };
    restyle();
  },
);

onUnmounted(() => {
  stopCardDrag?.();
  clearTimeout(zoomTimer);
  clearTimeout(resizeFitTimer);
  if (frame !== undefined) cancelAnimationFrame(frame);
  themeObserver?.disconnect();
  stopPrintPreparing?.();
  window.removeEventListener("beforeprint", onBeforePrint);
  window.removeEventListener("afterprint", onAfterPrint);
  resizeObserver?.disconnect();
  gradients.dispose();
  selectionHalo.dispose();
  sourceHalo.dispose();
  /* v8 ignore else -- @preserve */
  if (graphInstance) {
    graphInstance._destructor();
    graphInstance = undefined;
  }
});
</script>

<template>
  <div
    class="query-graph-wrapper"
    :class="{ compact }"
    @pointermove="onPointerMove"
    @pointerleave="onPointerLeave"
  >
    <div
      ref="graphContainer"
      class="query-graph"
      :class="{
        hovering: isHovering,
        'adding-edge': actions.pendingEdgeSourceId.value !== undefined,
      }"
      data-testid="query-graph"
      @contextmenu.prevent
    ></div>
    <!-- The mouse wheel and touch zoom too; these work for every pointer. -->
    <div
      class="graph-zoom no-print"
      role="group"
      aria-label="Graph view"
      data-testid="graph-zoom"
    >
      <button
        type="button"
        class="button"
        title="Zoom in"
        aria-label="Zoom in"
        data-testid="graph-zoom-in"
        @click="zoomIn"
      >
        +
      </button>
      <button
        type="button"
        class="button"
        title="Zoom out"
        aria-label="Zoom out"
        data-testid="graph-zoom-out"
        @click="zoomOut"
      >
        −
      </button>
      <button
        type="button"
        class="button"
        title="Fit the graph in the view"
        aria-label="Fit the graph in the view"
        data-testid="graph-zoom-fit"
        @click="fitView"
      >
        Fit
      </button>
    </div>
    <canvas
      ref="picture"
      class="print-only graph-print-image"
      role="img"
      aria-label="Graph"
      data-testid="graph-print-image"
    ></canvas>
    <div class="graph-overlay" data-testid="graph-overlay">
      <svg class="overlay-lines" aria-hidden="true">
        <defs>
          <marker
            :id="markerId"
            viewBox="0 0 10 10"
            refX="9"
            refY="5"
            markerWidth="7"
            markerHeight="7"
            orient="auto-start-reverse"
          >
            <path d="M 0 0 L 10 5 L 0 10 z" class="arrow-head" />
          </marker>
        </defs>
        <template
          v-for="element in actions.pinnedElements.value"
          :key="element.id"
        >
          <line
            v-if="pinAnchors[element.id]"
            class="leader-line"
            :x1="pinAnchors[element.id]!.x"
            :y1="pinAnchors[element.id]!.y"
            :x2="pinAnchors[element.id]!.x + cardOffset(element.id).x"
            :y2="pinAnchors[element.id]!.y + cardOffset(element.id).y"
          />
        </template>
        <Transition name="rubber-band">
          <line
            v-if="rubberBand"
            class="rubber-band"
            :class="{ snapped: rubberBand.snapped }"
            data-testid="graph-rubber-band"
            :x1="rubberBand.from.x"
            :y1="rubberBand.from.y"
            :x2="rubberBand.to.x"
            :y2="rubberBand.to.y"
            :marker-end="`url(#${markerId})`"
          />
        </Transition>
      </svg>
      <template
        v-for="element in actions.pinnedElements.value"
        :key="element.id"
      >
        <PinnedCard
          v-if="pinAnchors[element.id]"
          :element="element"
          :x="pinAnchors[element.id]!.x + cardOffset(element.id).x"
          :y="pinAnchors[element.id]!.y + cardOffset(element.id).y"
          @unpin="actions.unpin(element.id)"
          @open="actions.viewElement(element)"
          @drag-start="
            (event: PointerEvent) => startCardDrag(element.id, event)
          "
        />
      </template>
    </div>
  </div>
</template>

<style lang="less" scoped>
.query-graph-wrapper {
  position: relative;
  width: 100%;
  min-width: 0;
  height: 100%;
  min-height: 20rem;
  &.compact,
  &.compact .query-graph {
    min-height: 0;
  }
}
// A print button draws the graph about as high as it can print on one page.
@media screen {
  html.printing .query-graph-wrapper {
    max-height: 52rem;
  }
}
@media print {
  .query-graph-wrapper:has(.graph-print-image[data-taken]) .query-graph {
    display: none;
  }
  .graph-print-image:not([data-taken]) {
    display: none;
  }
  // Fits one page (A4 or Letter) with the results' heading.
  .graph-print-image {
    width: 100%;
    height: auto;
    max-height: 220mm;
    object-fit: contain;
    border: 1px solid var(--color-border);
    border-radius: 4px;
  }
}
// Bottom right: the colour legend is at the bottom left.
.graph-zoom {
  position: absolute;
  bottom: 0.5rem;
  right: 0.5rem;
  // Above the cards overlay.
  z-index: 1;
  display: flex;
  gap: 0.25rem;
  .button {
    min-width: 2rem;
    padding: 0.1rem 0.5rem;
  }
}
.graph-overlay {
  position: absolute;
  inset: 0;
  overflow: hidden;
  // Only the cards take the pointer; the graph below stays interactive.
  pointer-events: none;
}
.overlay-lines {
  position: absolute;
  inset: 0;
  width: 100%;
  height: 100%;
}
.leader-line {
  stroke: var(--color-text-muted);
  stroke-width: 1;
  stroke-dasharray: 2 3;
}
.rubber-band {
  stroke: var(--graph-selected-color);
  stroke-width: 2;
  stroke-dasharray: 6 4;
  animation: rubber-band-march 0.6s linear infinite;
  &.snapped {
    stroke-dasharray: none;
    animation: none;
  }
}
.arrow-head {
  fill: var(--graph-selected-color);
}
@keyframes rubber-band-march {
  to {
    stroke-dashoffset: -10;
  }
}
.rubber-band-leave-active {
  transition: opacity 0.25s ease;
}
.rubber-band-leave-to {
  opacity: 0;
}
.query-graph {
  position: relative;
  width: 100%;
  min-width: 0;
  height: 100%;
  min-height: 20rem;
  // Ignore the canvas' own size so the container (and the canvas with it) can shrink.
  contain: size;
  overflow: hidden;
  border: 1px solid var(--color-border);
  border-radius: 4px;
  background-color: var(--graph-background);

  &.hovering {
    cursor: pointer;
  }

  &.adding-edge {
    cursor: crosshair;
  }

  // Reset the library's default tooltip frame (class differs between versions).
  :deep(.scene-tooltip),
  :deep(.float-tooltip-kap) {
    padding: 0;
    background: none;
    border: none;
    box-shadow: none;
  }

  :deep(.graph-tooltip) {
    max-width: 20rem;
    padding: 0.4rem 0.6rem;
    border-radius: 0.4rem;
    border: 1px solid var(--color-border);
    background-color: var(--color-background-mute);
    color: var(--color-text);
    font-size: 0.8rem;
    line-height: 1.3;
    box-shadow: 0 4px 10px var(--shadow-color);
  }

  :deep(.graph-tooltip-title) {
    font-weight: bold;
    margin-bottom: 0.2rem;
  }

  :deep(.graph-tooltip-alias) {
    font-weight: normal;
    color: var(--color-text-muted);
  }

  :deep(.graph-tooltip-key) {
    color: var(--color-text-muted);
  }

  :deep(.graph-tooltip-tag) {
    font-size: 0.7rem;
    padding: 0 0.3rem;
    border-radius: 0.3rem;
    border: 1px solid var(--color-border);
    color: var(--color-text-muted);
  }

  :deep(.graph-tooltip-hint) {
    margin-top: 0.2rem;
    font-size: 0.7rem;
    color: var(--color-text-muted);
  }

  :deep(.graph-tooltip-more) {
    color: var(--color-text-muted);
    font-style: italic;
  }
}
</style>
