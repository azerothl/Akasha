// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { ChatCompositionBar } from "./ChatCompositionBar";

afterEach(cleanup);

it("keeps all four composer modes in sync with agent mode and leaves the other switches independent", () => {
  const props = {
    locale: "fr" as const,
    composerMode: "agent" as const,
    agentMode: true,
    webSearchEnabled: false,
    incognito: true,
    onComposerModeChange: vi.fn(),
    onAgentModeChange: vi.fn(),
    onWebSearchChange: vi.fn(),
    onIncognitoChange: vi.fn(),
  };
  const { rerender } = render(<ChatCompositionBar {...props} />);
  const modes = screen.getByRole("combobox", { name: "Mode agent" });
  for (const mode of ["ask", "code", "architect", "agent"]) {
    fireEvent.change(modes, { target: { value: mode } });
    expect(props.onComposerModeChange).toHaveBeenLastCalledWith(mode);
    expect(props.onAgentModeChange).toHaveBeenLastCalledWith(mode !== "ask");
  }
  expect(props.onIncognitoChange).not.toHaveBeenCalled();
  expect(props.onWebSearchChange).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole("button", { name: "Web", pressed: false }));
  fireEvent.click(screen.getByRole("button", { name: "Incognito", pressed: true }));
  expect(props.onIncognitoChange).toHaveBeenCalledWith(false);
  expect(props.onWebSearchChange).toHaveBeenCalledWith(true);
  rerender(<ChatCompositionBar {...props} locale="en" disabled />);
  expect(screen.getByRole("combobox", { name: "Agent mode" }).hasAttribute("disabled")).toBe(true);
  for (const button of screen.getAllByRole("button")) expect(button.hasAttribute("disabled")).toBe(true);
});
