// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
import { BrainPilotPanel } from "./BrainPilotPanel";

afterEach(cleanup);

const proposalId = "b7032ef0-3cc3-4217-9e7c-f572b285f8ba";

test("refreshes the same proposal and shows the verified diff and desktop path", async () => {
  const request = vi.fn()
    .mockResolvedValueOnce({ ok: true, text: JSON.stringify({
      result: { structuredContent: { proposal_id: proposalId, status: "running" } },
    }) })
    .mockResolvedValueOnce({ ok: true, text: JSON.stringify({
      result: { structuredContent: {
        proposal_id: proposalId,
        status: "awaiting_approval", validation: { status: "passed" },
        verified_diff: "-VALUE = 1\n+VALUE = 2", diff_sha256: "verified-hash",
        proposal_path: "C:/pilot/proposals/proposal", file: "value.py", test: "check.py",
      } },
    }) });
  render(<BrainPilotPanel request={request} locale="en" />);
  fireEvent.change(screen.getByLabelText("Proposal ID"), { target: { value: proposalId } });
  fireEvent.click(screen.getByRole("button", { name: "Refresh status" }));
  await screen.findByText("Validating in Windows Sandbox");
  fireEvent.click(screen.getByRole("button", { name: "Refresh status" }));
  await screen.findByText("Verified diff ready for review in Brain");
  expect(screen.getByText("verified-hash")).toBeTruthy();
  expect(screen.getByText("C:/pilot/proposals/proposal")).toBeTruthy();
  expect(screen.getByText(/\+VALUE = 2/)).toBeTruthy();
  expect(request).toHaveBeenLastCalledWith("POST", "/api/mcp/runtime/brain/status",
    JSON.stringify({ proposal_id: proposalId }));
});

test("distinguishes preparation failure from an unavailable service", async () => {
  const request = vi.fn()
    .mockResolvedValueOnce({ ok: true, text: JSON.stringify({ result: { structuredContent: {
      proposal_id: proposalId,
      status: "failed", error: { code: "sandbox_test_failed", message: "The test failed." },
    } } }) })
    .mockResolvedValueOnce({ ok: false, text: "" });
  render(<BrainPilotPanel request={request} locale="en" />);
  fireEvent.change(screen.getByLabelText("Proposal ID"), { target: { value: proposalId } });
  fireEvent.click(screen.getByRole("button", { name: "Refresh status" }));
  await screen.findByText("The test failed.");
  fireEvent.click(screen.getByRole("button", { name: "Refresh status" }));
  expect((await screen.findByRole("alert")).textContent).toContain("Brain is unavailable");
  expect(screen.queryByText("The test failed.")).toBeNull();
});

test("discards a diff returned for a different proposal", async () => {
  const request = vi.fn().mockResolvedValue({ ok: true, text: JSON.stringify({
    result: { structuredContent: {
      proposal_id: "c2d61330-cc3e-4128-aa75-79e469d7ca6a",
      status: "awaiting_approval", verified_diff: "-VALUE = 1\n+VALUE = 2",
    } },
  }) });
  render(<BrainPilotPanel request={request} locale="en" />);
  fireEvent.change(screen.getByLabelText("Proposal ID"), { target: { value: proposalId } });
  fireEvent.click(screen.getByRole("button", { name: "Refresh status" }));
  expect((await screen.findByRole("alert")).textContent).toContain("Brain did not return the requested proposal.");
  expect(screen.queryByText(/\+VALUE = 2/)).toBeNull();
});
