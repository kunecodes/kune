import { createContext } from "react";

// The thread a timeline belongs to: where its agent runs, and which agent it is.
export const ThreadContext = createContext<{ cwd?: string; harness?: string }>({});
