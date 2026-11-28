import { useRef, useState } from "react";
import type { PendingAskUser } from "@/api/agent";
import { useAgentStore } from "@/state/agentStore";

export function AgentAskUserBar({ pending }: { pending: PendingAskUser }) {
  const answerAskUser = useAgentStore((s) => s.answerAskUser);
  const [answers, setAnswers] = useState<Record<number, string>>({});
  const [customs, setCustoms] = useState<Record<number, string>>({});
  const inputRefs = useRef<Record<number, HTMLInputElement | null>>({});

  const resolveAnswer = (qi: number): string => {
    const c = (customs[qi] || "").trim();
    if (c) return c;
    return (answers[qi] || "").trim();
  };

  const hasAnyAnswer = pending.questions.some((_, qi) => resolveAnswer(qi).length > 0);

  const submit = () => {
    const items: Array<{ prompt: string; answer: string }> = [];
    const lines: string[] = [];
    pending.questions.forEach((q, idx) => {
      const ans = resolveAnswer(idx);
      if (ans) {
        items.push({ prompt: q.prompt, answer: ans });
        lines.push(pending.questions.length > 1 ? `${q.prompt}: ${ans}` : ans);
      }
    });
    const finalAnswer = lines.join("\n").trim();
    if (!finalAnswer) return;
    void answerAskUser(finalAnswer, items);
  };

  return (
    <div className="ag-ask">
      {pending.questions.map((q, qi) => {
        const customVal = customs[qi] || "";
        const usingCustom = customVal.trim().length > 0;
        return (
          <div key={q.id || qi} style={{ display: "flex", flexDirection: "column", gap: 6 }}>
            <div className="ag-ask-q">{q.prompt}</div>
            <div className="ag-ask-opts">
              {q.options.map((opt, oi) => {
                const val = opt.text || opt.label;
                const selected = !usingCustom && answers[qi] === val;
                const expectsSuffix = /[:：]\s*$/.test(val);
                return (
                  <button
                    key={opt.id || oi}
                    type="button"
                    className={`ag-ask-opt${selected ? " selected" : ""}`}
                    onClick={() => {
                      if (expectsSuffix) {
                        setAnswers((prev) => ({ ...prev, [qi]: "" }));
                        setCustoms((prev) => ({ ...prev, [qi]: val }));
                        window.setTimeout(() => {
                          const inp = inputRefs.current[qi];
                          if (inp) {
                            inp.focus();
                            inp.setSelectionRange(val.length, val.length);
                          }
                        }, 0);
                        return;
                      }
                      if (pending.questions.length === 1) {
                        void answerAskUser(val, [{ prompt: q.prompt, answer: val }]);
                      } else {
                        setCustoms((prev) => ({ ...prev, [qi]: "" }));
                        setAnswers((prev) => ({ ...prev, [qi]: val }));
                      }
                    }}
                  >
                    {opt.label}
                  </button>
                );
              })}
            </div>
            <input
              ref={(el) => {
                inputRefs.current[qi] = el;
              }}
              type="text"
              className="ag-ask-input"
              placeholder={
                pending.questions.length > 1 ? "或输入本题自定义回答…" : "或输入自定义回答…"
              }
              value={customVal}
              onChange={(e) => {
                const next = e.target.value;
                setCustoms((prev) => ({ ...prev, [qi]: next }));
                if (next.trim()) {
                  setAnswers((prev) => ({ ...prev, [qi]: "" }));
                }
              }}
              onKeyDown={(e) => {
                if (e.key === "Enter" && !e.nativeEvent.isComposing) {
                  e.preventDefault();
                  submit();
                }
              }}
            />
          </div>
        );
      })}
      <div className="ag-ask-foot" style={{ justifyContent: "flex-end" }}>
        <button
          type="button"
          className="mini mini-accent"
          disabled={!hasAnyAnswer}
          onClick={submit}
        >
          回复
        </button>
      </div>
    </div>
  );
}
