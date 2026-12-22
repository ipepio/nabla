import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { PendingRequest, ReviewSession } from "./types";

export function listPendingRequests() {
  return invoke<PendingRequest[]>("list_pending_requests");
}

export function reviewSession(ticket: string) {
  return invoke<ReviewSession | null>("review_session", { ticket });
}

export function takeRequestReview() {
  return invoke<string | null>("take_request_review");
}

export function onRequestReview(handler: () => void) {
  return listen("review-request", handler);
}

export function onRequestsChanged(handler: () => void) {
  return listen("requests-changed", handler);
}
