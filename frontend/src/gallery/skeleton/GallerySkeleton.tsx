import { BookOpen, FileCode2, Folder } from "lucide-react";
import { BubbleEditorWorkspace } from "@/comic/BubbleEditorWorkspace";
import { isComicProjectAlbum } from "@/data";
import { useCollection, useCommands, useSession } from "@/state";
import { useBubbleEditorStore } from "@/state/bubbleEditorStore";
import { AlbumSidebar } from "../components/AlbumSidebar";
import { ArtworkGrid } from "../components/ArtworkGrid";
import { ComicReaderView } from "../components/ComicReaderView";
import { DocEditorPanel } from "../components/DocEditorPanel";
import { GalleryToolbar } from "../components/GalleryToolbar";
import { InspectorPanel } from "../components/InspectorPanel";
import { TestSetBar } from "../components/TestSetBar";
import { WorkbenchIconGrid } from "../components/WorkbenchIconGrid";

function GridSubItemsStrip() {
  const { childAlbums, filteredDocs } = useCollection();
  const { selectAlbum, openDocById } = useCommands();
  if (!childAlbums.length && !filteredDocs.length) return null;
  return (
    <div className="wb-grid-strip">
      {childAlbums.map((sub) => (
        <button
          key={`sub:${sub.id}`}
          type="button"
          className="wb-chip folder"
          onClick={() => selectAlbum(sub.id)}
        >
          {isComicProjectAlbum(sub) ? <BookOpen size={14} /> : <Folder size={14} />}
          <span>{sub.name}</span>
          <em className="wb-chip-n">{sub.count ?? 0}</em>
        </button>
      ))}
      {filteredDocs.map((doc) => (
        <button
          key={`doc:${doc.id}`}
          type="button"
          className="wb-chip doc"
          onClick={() => openDocById(doc.id)}
        >
          <FileCode2 size={14} />
          <span>{doc.name}</span>
        </button>
      ))}
    </div>
  );
}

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
        ) : layoutMode === "icons" ? (
          <WorkbenchIconGrid />
        ) : layoutMode === "reader" ? (
          <ComicReaderView />
        ) : (
          <>
            <GridSubItemsStrip />
            <ArtworkGrid />
          </>
        )}
      </div>
      <InspectorPanel />
    </section>
  );
}
