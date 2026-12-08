/**
 * [INPUT]: 依赖 React 运行时、shared 公共契约
 * [OUTPUT]: 对外提供 InspectorPanel
 * [POS]: shared 层的跨功能复用的界面基础，不依赖具体 feature
 * [PROTOCOL]: 变更时更新此头部，然后检查 AGENTS.md
 */
import { motion, useReducedMotion } from "motion/react";
import type { MouseEvent, ReactNode } from "react";
import type { AssistantPresentation } from "@/shared/types";
import { cn } from "@/shared/lib/utils";

interface InspectorPanelProps {
  ai: ReactNode;
  presentation: AssistantPresentation;
  onResizeStart: (event: MouseEvent<HTMLDivElement>) => void;
  onActivate: () => void;
}

export function InspectorPanel({ ai, presentation, onResizeStart, onActivate }: InspectorPanelProps) {
  const prefersReducedMotion = useReducedMotion();
  const docked = presentation === "docked";

  function activateFromPointer() {
    const activeElement = document.activeElement;
    if (activeElement instanceof HTMLElement && activeElement.closest(".cm-editor")) {
      activeElement.blur();
    }
    onActivate();
  }

  function guardEmptySurfaceMouseDown(event: MouseEvent<HTMLElement>) {
    if (event.button !== 0) return;
    const target = event.target;
    if (!(target instanceof Element)) return;
    if (
      target.closest(
        'button, input, textarea, select, a, [contenteditable="true"], [role="menuitem"], [data-slot="assistant-message"], [data-slot="assistant-approval-dock"]',
      )
    ) {
      return;
    }
    event.preventDefault();
  }

  return (
    <motion.aside
      initial={prefersReducedMotion ? false : hiddenTransitionState(presentation)}
      animate={{ opacity: 1, scale: 1, x: 0, y: 0 }}
      exit={prefersReducedMotion ? { opacity: 0 } : hiddenTransitionState(presentation)}
      transition={{ duration: prefersReducedMotion ? 0.1 : docked ? 0.2 : 0.24, ease: [0.22, 1, 0.36, 1] }}
      className={cn(
        "inspector assistant-surface [backface-visibility:hidden] [contain:layout_paint] [will-change:transform,opacity]",
        `assistant-surface--${presentation}`,
      )}
      data-presentation={presentation}
      aria-label="AI 助手"
      onPointerDownCapture={activateFromPointer}
      onMouseDownCapture={guardEmptySurfaceMouseDown}
      onFocusCapture={onActivate}
    >
      {docked ? <div className="inspector-resize-handle" onMouseDown={onResizeStart} /> : null}
      {ai}
    </motion.aside>
  );
}

function hiddenTransitionState(presentation: AssistantPresentation) {
  return presentation === "floating" ? { opacity: 0, scale: 0.18, x: 22, y: 22 } : { opacity: 0, x: 16, y: 0 };
}
