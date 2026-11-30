// SPDX-License-Identifier: GPL-3.0-or-later
import * as RadixToast from "@radix-ui/react-toast";
import type { ReactNode, Ref } from "react";
import { Icon, type IconName } from "../icons/index.ts";
import { Button } from "./Button.tsx";
import { cx } from "./cx.ts";
import { IconButton } from "./IconButton.tsx";
import { ProgressBar } from "./ProgressBar.tsx";

/** `agent`: what an agent did or tried, in agent colour with the agent mark (design/README.md). */
export type ToastTone = "success" | "info" | "warning" | "danger" | "job" | "agent";

const TONE_ICON: Record<ToastTone, IconName> = {
  success: "check",
  info: "info",
  warning: "triangle-alert",
  danger: "circle-alert",
  job: "download",
  agent: "sparkles",
};

/**
 * Success, info and agent notes dismiss themselves; warnings, errors and running jobs wait for a
 * person (an agent note that needs one passes its own `duration`).
 */
const AUTO_DISMISS_MS: Record<ToastTone, number> = {
  success: 5000,
  info: 5000,
  agent: 5000,
  warning: Number.POSITIVE_INFINITY,
  danger: Number.POSITIVE_INFINITY,
  job: Number.POSITIVE_INFINITY,
};

export interface ToastProviderProps {
  children: ReactNode;
  /** Landmark name for the viewport; F8 moves focus into it. */
  label?: string | undefined;
  /**
   * Extra class on the viewport, for a host that puts the stack somewhere of its own. The editor
   * uses it to place its notices over the preview rather than over the timeline (#301); without
   * it the stack keeps the design system's bottom-right corner.
   */
  viewportClassName?: string | undefined;
}

/** Mount once near the app root. Renders the fixed viewport that toasts stack in. */
export function ToastProvider({ children, label, viewportClassName }: ToastProviderProps) {
  return (
    <RadixToast.Provider swipeDirection="right" {...(label ? { label } : {})}>
      {children}
      <RadixToast.Viewport className={cx("cw-toast-viewport", viewportClassName)} />
    </RadixToast.Provider>
  );
}

export interface ToastAction {
  label: string;
  /** Dispatches the command (`job.retry`, `fs.reveal`, ...). The toast closes afterwards. */
  onClick: () => void;
  /** `ghost` for secondary actions; keep one primary action. */
  variant?: "secondary" | "ghost" | undefined;
}

export interface ToastProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  tone: ToastTone;
  /** "Export complete", "Generation failed". */
  title: string;
  /** Real values: file names and timecodes. */
  message?: ReactNode;
  actions?: readonly ToastAction[] | undefined;
  /** Job variant: 0 to 100 with a progressbar. Update in place, then switch `tone` when done. */
  progress?: number | undefined;
  /** Job variant: the button at the right cancels the job instead of dismissing the toast. */
  onCancel?: (() => void) | undefined;
  /** Accessible name of the cancel button, e.g. "Cancel export". */
  cancelLabel?: string | undefined;
  /** Accessible name of the dismiss button; English when left out (the app passes its own). */
  dismissLabel?: string | undefined;
  /** Milliseconds before auto-dismiss; defaults by tone. Hover or focus pauses it. */
  duration?: number | undefined;
  className?: string | undefined;
  /** The toast's element, for a host that attaches behavior to it (the editor's context menu). */
  rootRef?: Ref<HTMLLIElement> | undefined;
}

/**
 * Transient outcome or job progress. Errors and warnings are announced assertively via Radix `type="foreground"`, others politely; no extra `role`, so nothing is announced twice.
 * Escape dismisses the focused toast. A toast nobody has to act on takes no pointer events, so a
 * click over it reaches what it covers (`data-actionable`, components.css). Must render inside a
 * `ToastProvider`.
 */
export function Toast({
  open,
  onOpenChange,
  tone,
  title,
  message,
  actions,
  progress,
  onCancel,
  cancelLabel = "Cancel job",
  dismissLabel = "Dismiss",
  duration,
  className,
  rootRef,
}: ToastProps) {
  const showCancel = tone === "job" && onCancel !== undefined;
  const ms = duration ?? AUTO_DISMISS_MS[tone];
  /**
   * Whether this toast is one a person has to deal with, which follows from what the toast is
   * rather than from a flag a caller remembers to pass: it carries actions, it cancels a running
   * job, or it waits to be dismissed instead of going by itself. Only those keep their pointer
   * events; a notice that passes on its own lets a click through to what it covers, so finishing
   * an import no longer eats the next click on the surface underneath (#301). The dismiss button
   * works either way: a control that is shown has to be clickable.
   */
  const actionable = (actions?.length ?? 0) > 0 || showCancel || !Number.isFinite(ms);
  return (
    <RadixToast.Root
      ref={rootRef}
      open={open}
      onOpenChange={onOpenChange}
      duration={ms}
      type={tone === "danger" || tone === "warning" ? "foreground" : "background"}
      className={cx("cw-toast", className)}
      data-tone={tone}
      data-actionable={actionable ? "true" : "false"}
    >
      <Icon name={TONE_ICON[tone]} size="md" className="cw-toast__icon" />
      <div className="cw-toast__main">
        <RadixToast.Title className="cw-toast__title body-strong">{title}</RadixToast.Title>
        {tone === "job" && progress !== undefined ? (
          <ProgressBar value={progress} label={title} />
        ) : null}
        {message ? (
          <RadixToast.Description className="cw-toast__text body">{message}</RadixToast.Description>
        ) : null}
        {actions && actions.length > 0 ? (
          <div className="cw-toast__actions">
            {actions.map((action) => (
              <RadixToast.Action key={action.label} altText={action.label} asChild>
                <Button size="sm" variant={action.variant ?? "secondary"} onClick={action.onClick}>
                  {action.label}
                </Button>
              </RadixToast.Action>
            ))}
          </div>
        ) : null}
      </div>
      {showCancel ? (
        <IconButton size="sm" icon="x" label={cancelLabel} onClick={onCancel} />
      ) : (
        <RadixToast.Close asChild>
          <IconButton size="sm" icon="x" label={dismissLabel} />
        </RadixToast.Close>
      )}
    </RadixToast.Root>
  );
}
