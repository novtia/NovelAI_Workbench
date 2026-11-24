import { AGENT_PANEL_DEFAULT, clampAgentWidth, useAgentStore } from "@/state/agentStore";

export function AgentSplitHandle() {
  const open = useAgentStore((s) => s.panelOpen);
  if (!open) return null;

  return (
    <div
      className="ag-split"
      role="separator"
      aria-orientation="vertical"
      aria-label="调整右侧智能体面板宽度"
      onPointerDown={(e) => {
        if (e.button !== 0) return;
        e.preventDefault();
        const el = e.currentTarget;
        const app = document.getElementById("app");
        const startX = e.clientX;
        const startW = useAgentStore.getState().panelWidth;
        const vw = window.innerWidth;
        let value = startW;
        let raf = 0;

        const paint = () => {
          raf = 0;
          app?.style.setProperty("--wb-agent-w", `${value}px`);
        };

        document.body.classList.add("is-resizing");
        el.classList.add("is-on");
        el.setPointerCapture(e.pointerId);

        const move = (ev: PointerEvent) => {
          const dx = ev.clientX - startX;
          value = clampAgentWidth(startW - dx, vw);
          if (!raf) raf = requestAnimationFrame(paint);
        };

        let done = false;
        const finish = () => {
          if (done) return;
          done = true;
          el.removeEventListener("pointermove", move);
          el.removeEventListener("pointerup", finish);
          el.removeEventListener("pointercancel", finish);
          el.removeEventListener("lostpointercapture", finish);
          if (raf) cancelAnimationFrame(raf);
          app?.style.setProperty("--wb-agent-w", `${value}px`);
          document.body.classList.remove("is-resizing");
          el.classList.remove("is-on");
          useAgentStore.getState().setPanelWidth(value);
        };

        el.addEventListener("pointermove", move);
        el.addEventListener("pointerup", finish);
        el.addEventListener("pointercancel", finish);
        el.addEventListener("lostpointercapture", finish);
      }}
      onDoubleClick={() => useAgentStore.getState().setPanelWidth(AGENT_PANEL_DEFAULT)}
    />
  );
}
