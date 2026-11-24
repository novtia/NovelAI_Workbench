import { useState } from "react";
import type { PendingAskUser } from "@/api/agent";
import { useAgentStore } from "@/state/agentStore";

export function AgentAskUserBar({ pending }: { pending: PendingAskUser }) {
  const answerAskUser = useAgentStore((s) => s.answerAskUser);
  const [answers, setAnswers] = useState<Record<number, string>>({});
  const [custom, setCustom] = useState("");

  const submit = () => {
    const items: Array<{ prompt: string; answer: string }> = [];
    const lines: string[] = [];
    pending.questions.forEach((q, idx) => {
      const picked = answers[idx] || "";
      const ans = idx === pending.questions.length - 1 && custom.trim() ? custom.trim() : picked;
      if (ans) {
        items.push({ prompt: q.prompt, answer: ans });
        lines.push(pending.questions.length > 1 ? `${q.prompt}: ${ans}` : ans);
      }
    });
    const finalAnswer = lines.join("\n").trim() || custom.trim();
    if (!finalAnswer) return;
    void answerAskUser(finalAnswer, items);
  };

  return (
    <div className="ag-ask">
      {pending.questions.map((q, qi) => (
        <div key={q.id || qi} style={{ display: "flex", flexDirection: "column", gap: 6 }}>
          <div className="ag-ask-q">{q.prompt}</div>
          <div className="ag-ask-opts">
            {q.options.map((opt, oi) => {
              const val = opt.text || opt.label;
              const selected = answers[qi] === val;
              return (
                <button
                  key={opt.id || oi}
                  type="button"
                  className={`ag-ask-opt${selected ? " selected" : ""}`}
                  onClick={() => {
                    if (pending.questions.length === 1) {
                      void answerAskUser(val, [{ prompt: q.prompt, answer: val }]);
                    } else {
                      setAnswers((prev) => ({ ...prev, [qi]: val }));
                    }
                  }}
                >
                  {opt.label}
                </button>
              );
            })}
          </div>
        </div>
      ))}
      <div className="ag-ask-foot">
        <input
          type="text"
          className="ag-ask-input"
          placeholder="或输入自定义回答…"
          value={custom}
          onChange={(e) => setCustom(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter") {
              e.preventDefault();
              submit();
            }
          }}
        />
        <button type="button" className="mini mini-accent" onClick={submit}>
          回复
        </button>
      </div>
    </div>
  );
}
