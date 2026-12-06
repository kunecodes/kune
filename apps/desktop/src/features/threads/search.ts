import type { Project, Thread } from "@kunecodes/shared";

export const threadTitle = (thread: Thread) => thread.title ?? "New thread";

export const normalizeQuery = (query: string) => query.trim().toLowerCase();

// `query` is normalized; empty matches everything.
export const threadMatches = (thread: Thread, query: string) =>
    threadTitle(thread).toLowerCase().includes(query);

export const projectNameMatches = (project: Project, query: string) =>
    project.name.toLowerCase().includes(query);
