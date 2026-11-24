import ReactMarkdown from "react-markdown";
import remarkGfm from "remark-gfm";
import { handleStudioRpc } from "@/state/agentBridge";
import { pushToast } from "@/state/toast";

function CodeBlock({ className, children }: { className?: string; children?: React.ReactNode }) {
  const raw = String(children ?? "").replace(/\n$/, "");
  const lang = (className || "").replace(/^language-/, "") || "text";
  const isInline = !className && !raw.includes("\n");

  if (isInline) {
    return <code>{children}</code>;
  }

  const copy = () => {
    void navigator.clipboard.writeText(raw).then(() => pushToast("已复制内容"));
  };

  const applyToStudio = () => {
    void handleStudioRpc({
      requestId: "local",
      action: "update",
      open_studio: true,
      prompt: raw,
    }).catch((e) => pushToast(`填入生图室失败：${(e as Error).message}`, "error"));
  };

  return (
    <div className="ag-code-wrap">
      <div className="ag-code-bar">
        <span>{lang}</span>
        <div className="ag-code-ops">
          <button type="button" onClick={copy}>
            复制
          </button>
          <button type="button" onClick={applyToStudio} title="将该段文本作为主体提示词填入生图室">
            填入生图室
          </button>
        </div>
      </div>
      <pre>
        <code>{raw}</code>
      </pre>
    </div>
  );
}

export function ChatMarkdown({ text }: { text: string }) {
  return (
    <div className="ag-md">
      <ReactMarkdown
        remarkPlugins={[remarkGfm]}
        components={{
          code: ({ className, children }) => <CodeBlock className={className}>{children}</CodeBlock>,
        }}
      >
        {text}
      </ReactMarkdown>
    </div>
  );
}
