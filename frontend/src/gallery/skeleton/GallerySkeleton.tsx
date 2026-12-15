import { BubbleEditorWorkspace } from "@/comic/BubbleEditorWorkspace";
import { useCollection, useSession } from "@/state";
import { useBubbleEditorStore } from "@/state/bubbleEditorStore";
import { AlbumSidebar } from "../components/AlbumSidebar";
import { ComicReaderView } from "../components/ComicReaderView";
import { DocEditorPanel } from "../components/DocEditorPanel";
import { GalleryToolbar } from "../components/GalleryToolbar";
import { InspectorPanel } from "../components/InspectorPanel";
import { TestSetBar } from "../components/TestSetBar";
import { WorkbenchIconGrid } from "../components/WorkbenchIconGrid";

export function GallerySkeleton() {
  const view = useSession((s) => s.view);
  const { layoutMode, openDoc } = useCollection();
  const bubbleEditorOpen = useBubbleEditorStore((s) => s.open);
  return (
    <section className={`view${view === "gallery" ? " active" : ""}`} id="view-gallery">
      <AlbumSidebar />
      <div className="g-main">
        <GalleryToolbar />
        <TestSetBar />
        {openDoc ? (
          <DocEditorPanel doc={openDoc} />
        ) : bubbleEditorOpen ? (
          <BubbleEditorWorkspace />
        ) : layoutMode === "reader" ? (
          <ComicReaderView />
        ) : (
          <WorkbenchIconGrid />
        )}
      </div>
      <InspectorPanel />
    </section>
  );
}
