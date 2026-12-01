import {
  afterEach,
  describe,
  it,
  expect,
  vi,
  beforeEach,
  afterAll,
} from "vitest";
import { EventDispatcher } from "three";
import { enableAutoUnmount, mount } from "@vue/test-utils";
import QueryGraph from "./QueryGraph.vue";
import type { ColorRef } from "../../utils/graphColorRules";
import {
  GRAPH_THEME_FALLBACK,
  LINK_WIDTH,
  nodeRadius,
  nodeVal,
} from "../../utils/graphStyle";
import { HALO_SCALE } from "../../utils/selectionHalo";
import ForceGraph3D from "3d-force-graph";
import { convertElementsToGraphData } from "../../utils/graphDataUtils";
import { printElement } from "@agdb-studio/common/src/composables/print/print";
import { nextTick, reactive, ref } from "vue";
import {
  GRAPH_ACTIONS_KEY,
  createGraphActions,
} from "../../composables/graphActions";

const mockQueryRef = ref({
  id: "q1",
  isRunning: false,
  rows: { exec: [], exec_mut: [], context: [] },
  results: {},
  lastExecutedTab: undefined as "exec" | "exec_mut" | undefined,
});

// Graphs left mounted would still take part in later prints.
enableAutoUnmount(afterEach);
vi.mock("../../composables/queryStore", () => ({
  useQueryStore: () => ({
    getQuery: (_id: string) => mockQueryRef,
  }),
}));

vi.mock("../../utils/graphDataUtils", () => ({
  convertElementsToGraphData: vi.fn(() => ({ nodes: [], links: [] })),
  dedupeResultElements: vi.fn(() => []),
  dbValueToString: vi.fn(String),
  toDisplayValues: vi.fn(() => []),
  mergeGraphData: vi.fn(
    (query: { nodes: unknown[]; links: unknown[] }) => query,
  ),
  filterDanglingLinks: vi.fn(
    (data: { nodes: unknown[]; links: unknown[] }) => data,
  ),
}));

const sceneMock = vi.hoisted(() => ({ add: vi.fn() }));
const rendererMock = vi.hoisted(() => ({
  render: vi.fn(),
  setClearColor: vi.fn(),
  domElement: { width: 300, height: 200 },
}));

vi.mock("3d-force-graph", () => {
  const METHODS = [
    "graphData",
    "backgroundColor",
    "nodeRelSize",
    "nodeOpacity",
    "nodeColor",
    "nodeLabel",
    "linkOpacity",
    "linkMaterial",
    "linkColor",
    "linkWidth",
    "linkCurvature",
    "linkDirectionalArrowLength",
    "linkDirectionalArrowRelPos",
    "linkDirectionalArrowColor",
    "linkDirectionalParticles",
    "linkDirectionalParticleColor",
    "linkDirectionalParticleWidth",
    "linkDirectionalParticleSpeed",
    "nodeVal",
    "onEngineTick",
    "linkLabel",
    "onNodeHover",
    "onLinkHover",
    "onNodeClick",
    "onNodeRightClick",
    "onLinkClick",
    "onLinkRightClick",
    "onBackgroundClick",
    "onBackgroundRightClick",
    "onEngineStop",
    "height",
    "width",
    "d3ReheatSimulation",
    "zoomToFit",
    "emitParticle",
  ];
  const instance: Record<string, ReturnType<typeof vi.fn>> = {
    _destructor: vi.fn(),
    // Projects graph coordinates 1:1 to the screen.
    graph2ScreenCoords: vi.fn((x: number, y: number) => ({ x, y })),
    scene: vi.fn(() => sceneMock),
    renderer: vi.fn(() => rendererMock),
    camera: vi.fn(() => "camera"),
    cameraPosition: vi.fn(() => ({ x: 5, y: 6, z: 7 })),
    controls: vi.fn(() => ({ target: { x: 1, y: 2, z: 3 } })),
  };
  for (const method of METHODS) {
    instance[method] = vi.fn().mockReturnValue(instance);
  }

  const ForceGraph3D = vi.fn(function ForceGraph3DMock(_el: unknown) {
    return instance;
  });

  return {
    __esModule: true,
    default: ForceGraph3D,
  };
});

// jsdom has no ResizeObserver; capture the callback so tests can trigger resizes.
let resizeCallback: ResizeObserverCallback | undefined;
const resizeObserverDisconnect = vi.fn();
vi.stubGlobal(
  "ResizeObserver",
  class {
    constructor(callback: ResizeObserverCallback) {
      resizeCallback = callback;
    }
    observe = vi.fn();
    disconnect = resizeObserverDisconnect;
  },
);

describe("QueryGraph", () => {
  afterAll(() => {
    vi.unstubAllGlobals();
  });

  beforeEach(() => {
    vi.clearAllMocks();
    resizeCallback = undefined;
    mockQueryRef.value = {
      id: "q1",
      isRunning: false,
      rows: { exec: [], exec_mut: [], context: [] },
      results: {},
      lastExecutedTab: undefined,
    };
  });

  /** Mounts the graph with real graph actions backed by the mocked store. */
  const mountWithQueryId = (queryId = "q1") => {
    return mount(QueryGraph, {
      attachTo: document.body,
      global: {
        provide: {
          [GRAPH_ACTIONS_KEY as symbol]: createGraphActions(ref(queryId)),
        },
      },
    });
  };

  it("fails loudly when rendered without graph actions", () => {
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    expect(() => mount(QueryGraph)).toThrow(
      "QueryGraph must be rendered inside QueryResults",
    );
    warn.mockRestore();
  });

  it("renders the query graph container", async () => {
    const wrapper = mountWithQueryId();
    expect(wrapper.find(".query-graph").exists()).toBe(true);
    const event = new MouseEvent("contextmenu", { cancelable: true });
    wrapper.find(".query-graph").element.dispatchEvent(event);
    expect(event.defaultPrevented).toBe(true);
    wrapper.unmount();
  });

  it("initializes 3d-force-graph on mount with color callbacks", async () => {
    const wrapper = mountWithQueryId();
    await nextTick();

    expect(ForceGraph3D).toHaveBeenCalledTimes(1);
    const instance = vi.mocked(ForceGraph3D).mock.results[0]?.value;

    expect(instance?.graphData).toHaveBeenCalled();
    expect(instance?.nodeColor).toHaveBeenCalled();
    expect(instance?.linkColor).toHaveBeenCalled();
    expect(instance?.nodeLabel).toHaveBeenCalled();
    expect(instance?.linkLabel).toHaveBeenCalled();
    expect(instance?.height).toHaveBeenCalled();
    expect(instance?.width).toHaveBeenCalled();

    wrapper.unmount();
  });

  it("zooms in, out and to fit from its buttons", async () => {
    const wrapper = mountWithQueryId();
    await nextTick();
    const instance = vi.mocked(ForceGraph3D).mock.results[0]?.value;
    // The camera at (5, 6, 7) looks at (1, 2, 3).
    await wrapper.find("[data-testid=graph-zoom-in]").trigger("click");
    const [closer, lookAt, ms] = instance.cameraPosition.mock.calls.at(-1)!;
    expect(lookAt).toEqual({ x: 1, y: 2, z: 3 });
    expect(ms).toBe(250);
    expect(closer.x).toBeCloseTo(1 + 4 / 1.5);
    await wrapper.find("[data-testid=graph-zoom-out]").trigger("click");
    expect(instance.cameraPosition.mock.calls.at(-1)![0]).toEqual({
      x: 7,
      y: 8,
      z: 9,
    });

    // Without a target the camera zooms towards the origin.
    instance.controls.mockReturnValueOnce({});
    instance.cameraPosition.mockReturnValueOnce({ x: 3 });
    await wrapper.find("[data-testid=graph-zoom-out]").trigger("click");
    expect(instance.cameraPosition.mock.calls.at(-1)![0]).toEqual({
      x: 4.5,
      y: 0,
      z: 0,
    });

    await wrapper.find("[data-testid=graph-zoom-fit]").trigger("click");
    expect(instance.zoomToFit).toHaveBeenLastCalledWith(400, 40);
    wrapper.unmount();
  });

  it("resizes the graph with its container and stops observing on unmount", async () => {
    const wrapper = mountWithQueryId();
    await nextTick();
    const instance = vi.mocked(ForceGraph3D).mock.results[0]?.value;

    resizeCallback?.(
      [{ contentRect: { width: 640, height: 320 } } as ResizeObserverEntry],
      {} as ResizeObserver,
    );

    expect(instance?.height).toHaveBeenLastCalledWith(320);
    expect(instance?.width).toHaveBeenLastCalledWith(640);

    wrapper.unmount();
    expect(resizeObserverDisconnect).toHaveBeenCalled();
  });

  it("fits a resized box, unless the user moved the view", async () => {
    vi.useFakeTimers();
    try {
      const resize = (width: number) =>
        resizeCallback?.(
          [{ contentRect: { width, height: 200 } } as ResizeObserverEntry],
          {} as ResizeObserver,
        );
      const first = mountWithQueryId();
      await nextTick();
      const instance = vi.mocked(ForceGraph3D).mock.results[0]?.value;
      first.unmount();
      // The view the user drags, scrolls or pinches.
      const controls = Object.assign(new EventDispatcher<{ start: object }>(), {
        target: { x: 1, y: 2, z: 3 },
      });
      instance.controls.mockReturnValue(controls);
      const wrapper = mountWithQueryId();
      await nextTick();
      instance.zoomToFit.mockClear();

      // A shrinking widget: fitted once the resize settles.
      resize(300);
      resize(280);
      vi.advanceTimersByTime(149);
      expect(instance.zoomToFit).not.toHaveBeenCalled();
      vi.advanceTimersByTime(1);
      expect(instance.zoomToFit).toHaveBeenCalledTimes(1);
      expect(instance.zoomToFit).toHaveBeenLastCalledWith(0, 40);

      // Zoomed with a button: kept.
      await wrapper.find("[data-testid=graph-zoom-in]").trigger("click");
      resize(320);
      vi.advanceTimersByTime(200);
      expect(instance.zoomToFit).toHaveBeenCalledTimes(1);

      // Fitted again, then dragged: kept too.
      await wrapper.find("[data-testid=graph-zoom-fit]").trigger("click");
      resize(340);
      vi.advanceTimersByTime(200);
      expect(instance.zoomToFit).toHaveBeenCalledTimes(3);
      controls.dispatchEvent({ type: "start" });
      resize(360);
      vi.advanceTimersByTime(200);
      expect(instance.zoomToFit).toHaveBeenCalledTimes(3);

      // An empty box (e.g. a hidden tab) is not laid out.
      instance.width.mockClear();
      resize(0);
      expect(instance.width).not.toHaveBeenCalled();
      wrapper.unmount();
      instance.controls.mockImplementation(() => ({
        target: { x: 1, y: 2, z: 3 },
      }));
    } finally {
      vi.useRealTimers();
    }
  });

  it("has no minimum height in a small box", async () => {
    const wrapper = mount(QueryGraph, {
      props: { compact: true },
      global: {
        provide: {
          [GRAPH_ACTIONS_KEY as symbol]: createGraphActions(ref("q1")),
        },
      },
    });
    expect(wrapper.classes()).toContain("compact");
    expect(mountWithQueryId().classes()).not.toContain("compact");
  });

  it("updates graph when query results change", async () => {
    vi.useFakeTimers();
    const wrapper = mountWithQueryId();
    await nextTick();

    const instance = vi.mocked(ForceGraph3D).mock.results[0]?.value;
    const initialCallCount = instance?.graphData.mock.calls.length ?? 0;

    const { convertElementsToGraphData } =
      await import("../../utils/graphDataUtils");
    vi.mocked(convertElementsToGraphData).mockReturnValue({
      nodes: [{ id: 1, values: [], rawValues: [], source: "query" }],
      links: [],
    });

    mockQueryRef.value = {
      ...mockQueryRef.value,
      results: {
        exec: [
          { result: 1, elements: [{ id: 1, from: 0, to: 0, values: [] }] },
        ],
      },
      lastExecutedTab: "exec",
    };
    await nextTick();

    expect(instance?.graphData.mock.calls.length).toBeGreaterThan(
      initialCallCount,
    );
    expect(instance?.d3ReheatSimulation).toHaveBeenCalled();

    vi.advanceTimersByTime(300);
    expect(instance?.zoomToFit).toHaveBeenCalledWith(400);

    vi.useRealTimers();
    wrapper.unmount();
  });

  it("merges context results alongside query results", async () => {
    mockQueryRef.value = {
      ...mockQueryRef.value,
      results: {
        exec: [
          { result: 1, elements: [{ id: 1, from: 0, to: 0, values: [] }] },
        ],
        context: [
          { result: 2, elements: [{ id: 2, from: 0, to: 0, values: [] }] },
        ],
      },
      lastExecutedTab: "exec",
    };

    const wrapper = mountWithQueryId();
    await nextTick();

    const { mergeGraphData } = await import("../../utils/graphDataUtils");
    expect(mergeGraphData).toHaveBeenCalled();

    wrapper.unmount();
  });

  it("filters dangling links from graph data", async () => {
    mockQueryRef.value = {
      ...mockQueryRef.value,
      results: {
        exec: [
          { result: 1, elements: [{ id: 1, from: 0, to: 0, values: [] }] },
        ],
      },
      lastExecutedTab: "exec",
    };

    const wrapper = mountWithQueryId();
    await nextTick();

    const { filterDanglingLinks } = await import("../../utils/graphDataUtils");
    expect(filterDanglingLinks).toHaveBeenCalled();

    wrapper.unmount();
  });

  it("cancels pending zoom timer on rapid data updates", async () => {
    vi.useFakeTimers();
    const wrapper = mountWithQueryId();
    await nextTick();

    const instance = vi.mocked(ForceGraph3D).mock.results[0]?.value;
    const { convertElementsToGraphData } =
      await import("../../utils/graphDataUtils");
    vi.mocked(convertElementsToGraphData).mockReturnValue({
      nodes: [{ id: 1, values: [], rawValues: [], source: "query" }],
      links: [],
    });

    // First update — starts a timer
    mockQueryRef.value = {
      ...mockQueryRef.value,
      results: {
        exec: [
          { result: 1, elements: [{ id: 1, from: 0, to: 0, values: [] }] },
        ],
      },
      lastExecutedTab: "exec",
    };
    await nextTick();

    // Second update before the 300ms timer fires — old timer should be cancelled
    mockQueryRef.value = {
      ...mockQueryRef.value,
      results: {
        exec: [
          { result: 2, elements: [{ id: 2, from: 0, to: 0, values: [] }] },
        ],
      },
      lastExecutedTab: "exec",
    };
    await nextTick();

    vi.advanceTimersByTime(300);
    // zoomToFit should only fire once (the second timer), not twice
    expect(instance?.zoomToFit).toHaveBeenCalledTimes(1);

    vi.useRealTimers();
    wrapper.unmount();
  });

  it("clears zoom timer and calls _destructor on unmount", async () => {
    vi.useFakeTimers();
    const wrapper = mountWithQueryId();
    await nextTick();

    const instance = vi.mocked(ForceGraph3D).mock.results[0]?.value;
    const { convertElementsToGraphData } =
      await import("../../utils/graphDataUtils");
    vi.mocked(convertElementsToGraphData).mockReturnValue({
      nodes: [{ id: 1, values: [], rawValues: [], source: "query" }],
      links: [],
    });

    // Trigger a data update to start the zoom timer
    mockQueryRef.value = {
      ...mockQueryRef.value,
      results: {
        exec: [
          { result: 1, elements: [{ id: 1, from: 0, to: 0, values: [] }] },
        ],
      },
      lastExecutedTab: "exec",
    };
    await nextTick();

    // Unmount before the 300ms timer fires
    wrapper.unmount();
    vi.advanceTimersByTime(300);

    // zoomToFit should NOT fire after unmount — timer was cleared
    expect(instance?.zoomToFit).not.toHaveBeenCalled();
    expect(instance?._destructor).toHaveBeenCalled();

    vi.useRealTimers();
  });

  describe("interactions", () => {
    const node = { id: 1, values: [], rawValues: [], source: "query" };
    const link = {
      id: -2,
      values: [],
      rawValues: [],
      source: 1,
      target: 1,
      elementSource: "query",
    };

    const makeActions = () => ({
      offsets: reactive(new Map<number, { x: number; y: number }>()),
      cardOffset(id: number) {
        return this.offsets.get(id);
      },
      setCardOffset(id: number, offset: { x: number; y: number }) {
        this.offsets.set(id, offset);
      },
      graphData: ref({ nodes: [node], links: [link] }),
      selectedId: ref<number>(),
      pendingEdgeSourceId: ref<number>(),
      pinnedIds: ref<number[]>([]),
      pinnedElements: ref<object[]>([]),
      lastAddedEdgeId: ref<number>(),
      togglePin: vi.fn(),
      unpin: vi.fn(),
      paletteSize: ref(5),
      colorResolver: ref({}),
      colorOf: vi.fn((): ColorRef | undefined => undefined),
      sizeResolver: ref({}),
      sizeOf: vi.fn((_element: object): number | undefined => undefined),
      clickNode: vi.fn(),
      openMenu: vi.fn(),
      closeMenu: vi.fn(),
      viewElement: vi.fn(),
      dismiss: vi.fn(),
      // Adds a stored value, as the stored-values cache would.
      describeElement: vi.fn(<T extends object>(element: T) => ({
        ...element,
        values: [{ key: "stored", value: "yes" }],
      })),
    });

    const mountWithActions = (actions = makeActions()) => {
      const wrapper = mount(QueryGraph, {
        attachTo: document.body,
        global: {
          provide: {
            [GRAPH_ACTIONS_KEY as symbol]: actions,
          },
        },
      });
      const instance = vi.mocked(ForceGraph3D).mock.results[0]?.value;
      const handler = (name: string) =>
        instance?.[name].mock.calls[0]?.[0] as (...args: unknown[]) => void;
      return { wrapper, actions, instance, handler };
    };

    it("wires click and context menu handlers to graph actions", () => {
      const { wrapper, actions, handler } = mountWithActions();
      const event = { clientX: 5, clientY: 6, preventDefault: vi.fn() };

      handler("onNodeClick")(node);
      expect(actions.clickNode).toHaveBeenCalledWith(node, { pin: false });
      handler("onNodeClick")(node, { shiftKey: true });
      expect(actions.clickNode).toHaveBeenCalledWith(node, { pin: true });

      handler("onNodeRightClick")(node, event);
      expect(event.preventDefault).toHaveBeenCalled();
      expect(actions.openMenu).toHaveBeenCalledWith(node, 5, 6);

      handler("onLinkClick")(link);
      expect(actions.closeMenu).toHaveBeenCalled();
      expect(actions.viewElement).toHaveBeenCalledWith(link);
      handler("onLinkClick")(link, { shiftKey: true });
      expect(actions.togglePin).toHaveBeenCalledWith(link);
      expect(actions.viewElement).toHaveBeenCalledTimes(1);

      handler("onLinkRightClick")(link, { clientX: 1, clientY: 2 });
      expect(actions.openMenu).toHaveBeenCalledWith(link, 1, 2);

      handler("onBackgroundClick")();
      expect(actions.dismiss).toHaveBeenCalled();

      actions.closeMenu.mockClear();
      handler("onBackgroundRightClick")();
      expect(actions.closeMenu).toHaveBeenCalled();
      wrapper.unmount();
    });

    it("restyles on hover and shows a pointer cursor", async () => {
      const { wrapper, instance, handler } = mountWithActions();
      const calls = () => instance?.nodeColor.mock.calls.length ?? 0;
      const before = calls();

      handler("onNodeHover")(node);
      await nextTick();
      expect(calls()).toBeGreaterThan(before);
      expect(wrapper.find(".query-graph").classes()).toContain("hovering");

      handler("onNodeHover")(null);
      await nextTick();
      expect(wrapper.find(".query-graph").classes()).not.toContain("hovering");

      handler("onLinkHover")(link);
      await nextTick();
      expect(wrapper.find(".query-graph").classes()).toContain("hovering");
      handler("onLinkHover")(null);
      wrapper.unmount();

      // Late hover events after unmount do not touch the destroyed graph.
      const callsAfterUnmount = calls();
      handler("onNodeHover")(node);
      expect(calls()).toBe(callsAfterUnmount);
    });

    it("restyles when the selection or pending edge source changes", async () => {
      const { wrapper, actions, instance } = mountWithActions();
      const before = instance?.linkColor.mock.calls.length ?? 0;
      actions.selectedId.value = 1;
      await nextTick();
      actions.pendingEdgeSourceId.value = 1;
      await nextTick();
      expect(instance?.linkColor.mock.calls.length).toBe(before + 2);
      wrapper.unmount();
    });

    it("runs particles along the selected edge, keeping its colour", async () => {
      const { wrapper, actions, instance } = mountWithActions();
      const latest = (name: string) =>
        instance?.[name].mock.lastCall?.[0] as (link: object) => unknown;
      expect(latest("linkDirectionalParticles")(link)).toBe(0);
      actions.selectedId.value = link.id;
      await nextTick();
      expect(latest("linkDirectionalParticles")(link)).toBe(4);
      // Wider than the (highlighted) edge, so the particles show around it.
      expect(latest("linkDirectionalParticleWidth")(link)).toBe(
        (latest("linkWidth")(link) as number) + 2,
      );
      const other = { ...link, id: -9 };
      expect(latest("linkDirectionalParticleWidth")(other)).toBe(2);
      expect(latest("linkDirectionalParticleColor")(link)).toBe(
        GRAPH_THEME_FALLBACK.selected,
      );
      expect(latest("linkDirectionalParticleColor")(other)).toBe(
        latest("linkColor")(other),
      );
      wrapper.unmount();
    });

    describe("overlay", () => {
      let frames: FrameRequestCallback[] = [];
      const runFrame = async () => {
        const pending = frames;
        frames = [];
        for (const cb of pending) cb(0);
        await nextTick();
      };
      beforeEach(() => {
        frames = [];
        vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => {
          frames.push(cb);
          return frames.length;
        });
        vi.stubGlobal("cancelAnimationFrame", vi.fn());
      });
      afterEach(() => vi.unstubAllGlobals());

      // jsdom has no PointerEvent; a MouseEvent carries the same fields.
      const pointer = (type: string, init: MouseEventInit = {}) =>
        new MouseEvent(type, { bubbles: true, ...init });

      const laidOut = () => {
        const a = { ...node, x: 10, y: 20, z: 0 };
        const b = { ...node, id: 2, x: 50, y: 60, z: 0 };
        // As the library leaves them: endpoints replaced by node objects.
        const edge = { ...link, id: -3, source: a, target: b };
        const actions = makeActions();
        actions.graphData.value = {
          nodes: [a, b],
          links: [edge as unknown as typeof link],
        };
        return { actions, a, b, edge };
      };

      it("shows pinned cards next to their element and follows it", async () => {
        const { actions, a, edge } = laidOut();
        const { wrapper } = mountWithActions(actions);
        actions.pinnedIds.value = [1, -3];
        actions.pinnedElements.value = [
          { ...a, alias: "alice" },
          { ...edge, values: [{ key: "w", value: "5" }] },
        ];
        await nextTick();
        await runFrame();
        const cards = wrapper.findAll("[data-testid=pinned-card]");
        expect(cards).toHaveLength(2);
        expect(cards[0]?.text()).toContain("Node 1");
        expect(cards[0]?.text()).toContain("alice");
        expect(cards[0]?.attributes("style")).toContain("translate(28px, 2px)");
        // An edge's card sits at its middle.
        expect(cards[1]?.attributes("style")).toContain(
          "translate(48px, 22px)",
        );
        expect(cards[1]?.text()).toContain("1 → 2");
        expect(wrapper.findAll(".leader-line")).toHaveLength(2);

        a.x = 100;
        await runFrame();
        expect(
          wrapper.find("[data-testid=pinned-card]").attributes("style"),
        ).toContain("translate(118px, 2px)");

        await wrapper.find("[data-testid=pinned-card-unpin]").trigger("click");
        expect(actions.unpin).toHaveBeenCalledWith(1);
        await wrapper.find(".card-header").trigger("dblclick");
        expect(actions.viewElement).toHaveBeenCalled();
        wrapper.unmount();
      });

      it("moves a card by dragging its header", async () => {
        const { actions, a } = laidOut();
        const { wrapper } = mountWithActions(actions);
        actions.pinnedIds.value = [1];
        actions.pinnedElements.value = [a];
        await nextTick();
        await runFrame();
        const header = wrapper.find(".card-header");
        header.element.dispatchEvent(
          pointer("pointerdown", { button: 0, clientX: 0, clientY: 0 }),
        );
        window.dispatchEvent(
          pointer("pointermove", { clientX: 30, clientY: 40 }),
        );
        window.dispatchEvent(new Event("pointerup"));
        // Further moves no longer drag it.
        window.dispatchEvent(
          pointer("pointermove", { clientX: 99, clientY: 99 }),
        );
        await nextTick();
        expect(
          wrapper.find("[data-testid=pinned-card]").attributes("style"),
        ).toContain("translate(58px, 42px)");
        // The offset is kept with the pin.
        expect(actions.offsets.get(1)).toEqual({ x: 48, y: 22 });
        wrapper.unmount();
      });

      it("ends a drag on cancel and on unmount", async () => {
        const { actions, a } = laidOut();
        const { wrapper } = mountWithActions(actions);
        actions.pinnedIds.value = [1];
        actions.pinnedElements.value = [a];
        await nextTick();
        await runFrame();
        const header = wrapper.find(".card-header");
        const down = () =>
          header.element.dispatchEvent(
            pointer("pointerdown", { button: 0, clientX: 0, clientY: 0 }),
          );
        down();
        window.dispatchEvent(new Event("pointercancel"));
        window.dispatchEvent(
          pointer("pointermove", { clientX: 30, clientY: 40 }),
        );
        await nextTick();
        expect(
          wrapper.find("[data-testid=pinned-card]").attributes("style"),
        ).toContain("translate(28px, 2px)");
        down();
        // A second drag replaces the first.
        down();
        const remove = vi.spyOn(window, "removeEventListener");
        wrapper.unmount();
        expect(remove).toHaveBeenCalledWith(
          "pointermove",
          expect.any(Function),
        );
        remove.mockRestore();
      });

      it("hides cards of elements without a position yet", async () => {
        const actions = makeActions();
        const { wrapper } = mountWithActions(actions);
        actions.pinnedIds.value = [1, -2, 9];
        actions.pinnedElements.value = [node];
        await nextTick();
        await runFrame();
        expect(wrapper.find("[data-testid=pinned-card]").exists()).toBe(false);
        // Nothing attached any more: tracking stops.
        actions.pinnedIds.value = [];
        await nextTick();
        await runFrame();
        expect(frames).toHaveLength(0);
        wrapper.unmount();
      });

      type Halo = {
        visible: boolean;
        position: { x: number; y: number };
        scale: { x: number };
      };
      /** The selection halo and the add-edge source halo, as added to the scene. */
      const halos = () => {
        const [selection, source] = (sceneMock.add.mock.calls[0] ??
          []) as Halo[];
        return { selection: selection!, source: source! };
      };

      it("puts a halo around the selected node and the add-edge source", async () => {
        const { actions, a } = laidOut();
        const { wrapper } = mountWithActions(actions);
        const { selection, source } = halos();
        expect(selection.visible).toBe(false);
        expect(source.visible).toBe(false);

        actions.selectedId.value = 1;
        await nextTick();
        await runFrame();
        expect(selection.visible).toBe(true);
        expect(selection.position).toMatchObject({ x: 10, y: 20 });
        // Follows the node while it is selected.
        a.x = 30;
        await runFrame();
        expect(selection.position.x).toBe(30);

        // Adding an edge from another node marks both.
        actions.pendingEdgeSourceId.value = 2;
        await nextTick();
        await runFrame();
        expect(source.visible).toBe(true);
        expect(source.position).toMatchObject({ x: 50, y: 60 });
        expect(selection.visible).toBe(true);
        // From the selected node: one halo, the source's.
        actions.pendingEdgeSourceId.value = 1;
        await nextTick();
        await runFrame();
        expect(source.position.x).toBe(30);
        expect(selection.visible).toBe(false);

        actions.pendingEdgeSourceId.value = undefined;
        actions.selectedId.value = -3;
        await nextTick();
        await runFrame();
        expect(selection.visible).toBe(false);
        expect(source.visible).toBe(false);
        expect(frames).toHaveLength(0);
        wrapper.unmount();
      });

      it("stops following a selected node the graph doesn't show", async () => {
        const { actions } = laidOut();
        const { wrapper } = mountWithActions(actions);
        actions.selectedId.value = 99;
        await nextTick();
        await runFrame();
        expect(halos().selection.visible).toBe(false);
        expect(frames).toHaveLength(0);
        wrapper.unmount();
      });

      it("sizes nodes and edges, the halo around the sized node", async () => {
        const { actions, a, edge } = laidOut();
        actions.sizeOf.mockImplementation((element: object) =>
          (element as { id: number }).id === 1 ? 1 : undefined,
        );
        const { wrapper, instance } = mountWithActions(actions);
        const latest = (name: string) =>
          instance?.[name].mock.lastCall?.[0] as (element: object) => number;
        expect(latest("nodeVal")(a)).toBe(nodeVal(1));
        expect(latest("nodeVal")({ ...a, id: 2 })).toBe(1);
        expect(latest("linkWidth")(edge)).toBe(LINK_WIDTH);

        const halo = halos().selection;
        actions.selectedId.value = 1;
        await nextTick();
        await runFrame();
        expect(halo.scale.x).toBeCloseTo(nodeRadius(1) * HALO_SCALE);
        wrapper.unmount();
      });

      it("keeps the halo and the selected edge's particles still with reduced motion", async () => {
        vi.stubGlobal(
          "matchMedia",
          vi.fn((query: string) => ({
            matches: query.includes("reduced-motion"),
            addEventListener: vi.fn(),
            removeEventListener: vi.fn(),
          })),
        );
        const { actions, a, edge } = laidOut();
        const { wrapper, instance, handler } = mountWithActions(actions);
        const { selection } = halos();
        actions.selectedId.value = 1;
        await nextTick();
        await runFrame();
        expect(selection.visible).toBe(true);
        // Nothing pulses, so no frame is asked for until the layout moves.
        expect(frames).toHaveLength(0);
        a.x = 40;
        handler("onEngineTick")();
        await runFrame();
        expect(selection.position.x).toBe(40);
        expect(frames).toHaveLength(0);

        actions.selectedId.value = edge.id;
        await nextTick();
        const speed = instance?.linkDirectionalParticleSpeed.mock
          .lastCall?.[0] as (link: object) => number;
        expect(speed(edge)).toBe(0);
        expect(speed({ ...edge, id: -9 })).toBeGreaterThan(0);
        wrapper.unmount();
      });

      it("waits with the halo until the selected node is laid out", async () => {
        const actions = makeActions();
        const { wrapper } = mountWithActions(actions);
        const halo = halos().selection;
        actions.selectedId.value = 1;
        await nextTick();
        await runFrame();
        expect(halo.visible).toBe(false);
        // Keeps checking until the layout places the node.
        expect(frames).toHaveLength(1);
        wrapper.unmount();
      });

      it("draws a line from the add-edge source to the pointer, snapping to a target", async () => {
        const { actions, b } = laidOut();
        const { wrapper, handler } = mountWithActions(actions);
        actions.pendingEdgeSourceId.value = 1;
        await nextTick();
        await runFrame();
        // No pointer yet.
        expect(wrapper.find("[data-testid=graph-rubber-band]").exists()).toBe(
          false,
        );
        wrapper
          .find(".query-graph-wrapper")
          .element.dispatchEvent(
            pointer("pointermove", { clientX: 70, clientY: 80 }),
          );
        await runFrame();
        const line = wrapper.find("[data-testid=graph-rubber-band]");
        expect(line.attributes()).toMatchObject({
          x1: "10",
          y1: "20",
          x2: "70",
          y2: "80",
        });
        expect(line.classes()).not.toContain("snapped");
        expect(wrapper.find(".query-graph").classes()).toContain("adding-edge");

        handler("onNodeHover")(b);
        await runFrame();
        expect(
          wrapper.find("[data-testid=graph-rubber-band]").attributes(),
        ).toMatchObject({ x2: "50", y2: "60" });
        expect(
          wrapper.find("[data-testid=graph-rubber-band]").classes(),
        ).toContain("snapped");

        handler("onNodeHover")(null);
        wrapper
          .find(".query-graph-wrapper")
          .element.dispatchEvent(pointer("pointerleave"));
        await runFrame();
        expect(wrapper.find("[data-testid=graph-rubber-band]").exists()).toBe(
          false,
        );
        wrapper.unmount();
      });

      it("animates a new edge once it is in the graph", async () => {
        vi.useFakeTimers();
        const { actions, edge, a, b } = laidOut();
        const { wrapper, instance } = mountWithActions(actions);
        // Created, but the refreshed data is not there yet.
        actions.lastAddedEdgeId.value = -7;
        await nextTick();
        expect(instance?.emitParticle).not.toHaveBeenCalled();
        const created = { ...edge, id: -7 };
        actions.graphData.value = {
          nodes: [a, b],
          links: [created as unknown as typeof link],
        };
        await nextTick();
        vi.runAllTimers();
        expect(instance?.emitParticle).toHaveBeenCalledTimes(3);

        // An edge already shown is animated right away.
        actions.lastAddedEdgeId.value = undefined;
        await nextTick();
        actions.lastAddedEdgeId.value = -7;
        await nextTick();
        vi.runAllTimers();
        expect(instance?.emitParticle).toHaveBeenCalledTimes(6);
        vi.useRealTimers();
        wrapper.unmount();
      });
    });

    it("passes tooltips for nodes and links", () => {
      const { wrapper, handler } = mountWithActions();
      expect(handler("nodeLabel")(node)).toContain("Node 1");
      expect(handler("linkLabel")(link)).toContain("Edge -2");
      // Tooltips show the stored values, not only what the query returned.
      expect(handler("nodeLabel")(node)).toContain("stored");
      expect(handler("linkLabel")(link)).toContain("stored");
      wrapper.unmount();
    });

    it("re-reads the theme when the theme changes", async () => {
      const { wrapper, instance } = mountWithActions();
      const before = instance?.backgroundColor.mock.calls.length ?? 0;
      document.documentElement.dataset.theme = "dark";
      await Promise.resolve();
      expect(instance?.backgroundColor.mock.calls.length).toBe(before + 1);

      wrapper.unmount();
      // No longer followed after unmount.
      document.documentElement.dataset.theme = "light";
      await Promise.resolve();
      expect(instance?.backgroundColor.mock.calls.length).toBe(before + 1);
      delete document.documentElement.dataset.theme;
    });
  });

  describe("sizing and remount", () => {
    it("follows container size changes and disconnects on unmount", async () => {
      let callback: ResizeObserverCallback | undefined;
      const observe = vi.fn();
      const disconnect = vi.fn();
      vi.stubGlobal(
        "ResizeObserver",
        vi.fn(function (cb: ResizeObserverCallback) {
          callback = cb;
          return { observe, disconnect };
        }),
      );
      const wrapper = mountWithQueryId();
      const instance = vi.mocked(ForceGraph3D).mock.results[0]?.value;
      expect(observe).toHaveBeenCalled();

      const resize = (width: number, height: number) =>
        callback?.(
          [{ contentRect: { width, height } } as ResizeObserverEntry],
          {} as ResizeObserver,
        );
      resize(800, 600);
      expect(instance?.width).toHaveBeenLastCalledWith(800);
      expect(instance?.height).toHaveBeenLastCalledWith(600);

      instance?.width.mockClear();
      resize(0, 0);
      callback?.([], {} as ResizeObserver);
      expect(instance?.width).not.toHaveBeenCalled();

      wrapper.unmount();
      expect(disconnect).toHaveBeenCalled();
      // Resizes after unmount are ignored.
      resize(10, 10);
      expect(instance?.width).not.toHaveBeenCalled();
      vi.unstubAllGlobals();
    });

    it("zooms to fit on mount when there is data", async () => {
      vi.useFakeTimers();
      const { convertElementsToGraphData } =
        await import("../../utils/graphDataUtils");
      vi.mocked(convertElementsToGraphData).mockReturnValue({
        nodes: [{ id: 1, values: [], rawValues: [], source: "query" }],
        links: [],
      });
      mockQueryRef.value = {
        ...mockQueryRef.value,
        results: {
          exec: [
            { result: 1, elements: [{ id: 1, from: 0, to: 0, values: [] }] },
          ],
        },
        lastExecutedTab: "exec",
      };
      const wrapper = mountWithQueryId();
      const instance = vi.mocked(ForceGraph3D).mock.results[0]?.value;
      vi.advanceTimersByTime(300);
      expect(instance?.zoomToFit).toHaveBeenCalledWith(400);

      // Fits once more (with padding) when the layout settles, only once.
      const onEngineStop = instance?.onEngineStop.mock.calls[0]?.[0];
      onEngineStop();
      onEngineStop();
      expect(instance?.zoomToFit).toHaveBeenCalledWith(400, 40);
      expect(instance?.zoomToFit).toHaveBeenCalledTimes(2);
      wrapper.unmount();
      vi.useRealTimers();
    });
  });

  describe("printing", () => {
    let frames: FrameRequestCallback[] = [];
    const runFrames = () => {
      const pending = frames;
      frames = [];
      for (const cb of pending) cb(0);
    };
    /** Runs animation frames until the print is done (or a while). */
    const finish = async (printed: Promise<void>) => {
      let done = false;
      void printed.then(() => (done = true));
      for (let i = 0; i < 50 && !done; i++) {
        await Promise.resolve();
        runFrames();
      }
      await printed;
      await nextTick();
    };
    const drawImage = vi.fn();
    beforeEach(() => {
      frames = [];
      drawImage.mockClear();
      vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue({
        drawImage,
      } as unknown as CanvasRenderingContext2D);
      vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => {
        frames.push(cb);
        return frames.length;
      });
      vi.stubGlobal("cancelAnimationFrame", vi.fn());
      window.print = vi.fn();
      // Earlier tests leave elements in the graph.
      vi.mocked(convertElementsToGraphData).mockReturnValue({
        nodes: [],
        links: [],
      });
    });
    afterEach(() => {
      vi.unstubAllGlobals();
      vi.useRealTimers();
      vi.restoreAllMocks();
    });

    const picture = (wrapper: ReturnType<typeof mountWithQueryId>) =>
      wrapper.find<HTMLCanvasElement>("[data-testid=graph-print-image]");

    it("prints a picture of the graph drawn in the print colours", async () => {
      const wrapper = mountWithQueryId();
      const instance = vi.mocked(ForceGraph3D).mock.results[0]?.value;
      instance.backgroundColor.mockClear();
      await finish(printElement());
      expect(instance.backgroundColor).toHaveBeenCalledOnce();
      expect(rendererMock.render).toHaveBeenCalledWith(sceneMock, "camera");
      // Fitted to the print width for the picture, then the view comes back.
      expect(instance.zoomToFit).toHaveBeenCalledWith(0, 40);
      expect(instance.cameraPosition).toHaveBeenLastCalledWith(
        { x: 5, y: 6, z: 7 },
        { x: 1, y: 2, z: 3 },
        0,
      );
      expect(window.print).toHaveBeenCalled();
      expect(drawImage).toHaveBeenCalledWith(rendererMock.domElement, 0, 0);
      expect(picture(wrapper).attributes("data-taken")).toBe("");
      expect(picture(wrapper).element.width).toBe(300);
      expect(picture(wrapper).element.height).toBe(200);

      // Animation frames stay the test's own.
      vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
      window.dispatchEvent(new Event("afterprint"));
      expect(picture(wrapper).attributes("data-taken")).toBeUndefined();
      expect(picture(wrapper).element.width).toBe(0);
      // The screen colours are back after the print.
      vi.runAllTimers();
      expect(instance.backgroundColor).toHaveBeenCalledTimes(2);
      wrapper.unmount();
    });

    it("leaves the graph as it is for the print of another part", async () => {
      const wrapper = mountWithQueryId();
      await finish(printElement(document.createElement("div")));
      expect(window.print).toHaveBeenCalled();
      expect(rendererMock.render).not.toHaveBeenCalled();
      window.dispatchEvent(new Event("afterprint"));
      wrapper.unmount();
    });

    it("waits for the layout to settle before the picture", async () => {
      // Animation frames stay the test's own.
      vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
      vi.mocked(convertElementsToGraphData).mockReturnValue({
        nodes: [{ id: 1, values: [], rawValues: [], source: "query" }],
        links: [],
      });
      mockQueryRef.value = {
        ...mockQueryRef.value,
        results: {
          exec: [
            { result: 1, elements: [{ id: 1, from: 0, to: 0, values: [] }] },
          ],
        },
        lastExecutedTab: "exec",
      };
      const wrapper = mountWithQueryId();
      const instance = vi.mocked(ForceGraph3D).mock.results[0]?.value;
      const onEngineStop = instance.onEngineStop.mock.calls[0]?.[0];
      const printed = printElement();
      for (let i = 0; i < 5; i++) {
        await Promise.resolve();
        runFrames();
      }
      expect(rendererMock.render).not.toHaveBeenCalled();
      // The fit after the layout settles is waited for too.
      onEngineStop();
      await vi.advanceTimersByTimeAsync(399);
      expect(rendererMock.render).not.toHaveBeenCalled();
      await vi.advanceTimersByTimeAsync(1);
      await finish(printed);
      expect(rendererMock.render).toHaveBeenCalledOnce();
      window.dispatchEvent(new Event("afterprint"));

      // Settled once, the next print does not wait.
      onEngineStop();
      // A point to turn around without all its coordinates.
      instance.controls.mockReturnValueOnce({ target: {} });
      await finish(printElement());
      expect(rendererMock.render).toHaveBeenCalledTimes(2);
      expect(instance.cameraPosition).toHaveBeenLastCalledWith(
        { x: 5, y: 6, z: 7 },
        { x: 0, y: 0, z: 0 },
        0,
      );
      window.dispatchEvent(new Event("afterprint"));
      wrapper.unmount();
    });

    it("prints a graph that does not settle after a while", async () => {
      // Animation frames stay the test's own.
      vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
      vi.mocked(convertElementsToGraphData).mockReturnValue({
        nodes: [{ id: 1, values: [], rawValues: [], source: "query" }],
        links: [],
      });
      const wrapper = mountWithQueryId();
      // Controls without a point to turn around: the camera alone comes back.
      vi.mocked(
        ForceGraph3D,
      ).mock.results[0]?.value.controls.mockReturnValueOnce({});
      const printed = printElement();
      // The page is drawn at the print width before the graph is prepared.
      for (let i = 0; i < 10; i++) {
        await Promise.resolve();
        runFrames();
      }
      await vi.advanceTimersByTimeAsync(1999);
      expect(rendererMock.render).not.toHaveBeenCalled();
      await vi.advanceTimersByTimeAsync(1);
      await finish(printed);
      expect(rendererMock.render).toHaveBeenCalledOnce();
      expect(
        vi.mocked(ForceGraph3D).mock.results[0]?.value.cameraPosition,
      ).toHaveBeenLastCalledWith({ x: 5, y: 6, z: 7 }, undefined, 0);
      window.dispatchEvent(new Event("afterprint"));
      wrapper.unmount();
    });

    it("takes a picture as the graph is for the browser's own print", async () => {
      const wrapper = mountWithQueryId();
      rendererMock.setClearColor.mockClear();
      window.dispatchEvent(new Event("beforeprint"));
      // On the print background, drawn before the picture.
      expect(rendererMock.setClearColor).toHaveBeenCalledOnce();
      expect(
        rendererMock.setClearColor.mock.invocationCallOrder[0],
      ).toBeLessThan(rendererMock.render.mock.invocationCallOrder[0]!);
      // In place at once: the print is laid out before the next update.
      expect(picture(wrapper).attributes("data-taken")).toBe("");
      window.dispatchEvent(new Event("beforeprint"));
      expect(rendererMock.render).toHaveBeenCalledOnce();
      window.dispatchEvent(new Event("afterprint"));
      wrapper.unmount();
      // Gone with the graph.
      window.dispatchEvent(new Event("beforeprint"));
      expect(rendererMock.render).toHaveBeenCalledOnce();
      window.dispatchEvent(new Event("afterprint"));
    });
  });
});
