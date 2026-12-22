import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { AgentEvent } from "./agent-events";
import type {
  SessionSummary, TaskDefinition, TaskDesktop, TaskDraft, TaskRun, TaskSchedule, TaskSnapshot,
} from "./types";

export function listTasks(workspaceId: number) {
  return invoke<TaskSnapshot>("list_tasks", { workspaceId });
}

export function saveTask(workspaceId: number, id: string | null, revision: number | null, draft: TaskDraft) {
  return invoke<TaskDefinition>("save_task", { workspaceId, id, revision, draft });
}

export function pauseTask(workspaceId: number, id: string, revision: number, paused: boolean) {
  return invoke<void>("pause_task", { workspaceId, id, revision, paused });
}

export function deleteTask(workspaceId: number, id: string, revision: number) {
  return invoke<void>("delete_task", { workspaceId, id, revision });
}

export function runTask(workspaceId: number, id: string, revision: number, requestId: string, dueAt: number | null) {
  return invoke<TaskRun>("run_task", { workspaceId, id, revision, requestId, dueAt });
}

export function dismissTask(workspaceId: number, id: string, dueAt: number) {
  return invoke<void>("dismiss_task", { workspaceId, id, dueAt });
}

export function endTask(workspaceId: number, runId: string, cancel: boolean) {
  return invoke<void>("end_task", { workspaceId, runId, cancel });
}

export function suspendTasks(suspended: boolean) {
  return invoke<void>("suspend_tasks", { suspended });
}

export function previewSchedule(schedule: TaskSchedule) {
  return invoke<number[]>("preview_schedule", { schedule });
}

export function taskArtifact(workspaceId: number, runId: string) {
  return invoke<boolean>("task_artifact", { workspaceId, runId });
}

export function exportTaskOutput(workspaceId: number, runId: string, text: string) {
  return invoke<string>("export_task_output", { workspaceId, runId, text });
}

export function taskSession(workspaceId: number, runId: string) {
  return invoke<SessionSummary>("task_session", { workspaceId, runId });
}

export function taskAttention() {
  return invoke<[TaskRun, AgentEvent[]][]>("task_attention");
}

export function onTaskEvent(handler: (run: TaskRun) => void) {
  return listen<TaskRun>("task-event", ({ payload }) => handler(payload));
}

export function getTaskDesktop() {
  return invoke<TaskDesktop>("get_task_desktop");
}

export function setTaskDesktop(resident: boolean, login: boolean) {
  return invoke<TaskDesktop>("set_task_desktop", { resident, login });
}
