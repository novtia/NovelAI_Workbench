import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { Workbench } from "./app/Workbench";
import { WorkbenchProvider } from "@/state";
import { ArtistHoverProvider } from "./ui/ArtistHover";
import "./styles/app.css";
import "./styles/history.css";
import "./styles/media.css";
import "./styles/contextMenu.css";
import "./styles/studio.css";
import "./styles/extra.css";
import "./styles/theme.css";
import "./styles/agent.css";
import "./styles/galleryWorkbench.css";
import "./settings/settings.css";

const client = new QueryClient({
  defaultOptions: {
    queries: { staleTime: 30_000, refetchOnWindowFocus: false },
  },
});

export function App() {
  return (
    <QueryClientProvider client={client}>
      <WorkbenchProvider>
        <ArtistHoverProvider>
          <Workbench />
        </ArtistHoverProvider>
      </WorkbenchProvider>
    </QueryClientProvider>
  );
}
