import { z } from "zod";

export const PROJECTS_VERSION = 1;

export const Project = z.object({
    id: z.string().min(1),
    name: z.string().min(1),
    // Absolute path in the host OS's format.
    path: z.string().min(1),
    addedAt: z.number()
});
export type Project = z.infer<typeof Project>;

// Malformed entries are dropped instead of failing the whole list.
export const Projects = z.preprocess(
    (value) => (Array.isArray(value) ? value.filter((entry) => Project.safeParse(entry).success) : []),
    z.array(Project)
);
export type Projects = z.infer<typeof Projects>;
