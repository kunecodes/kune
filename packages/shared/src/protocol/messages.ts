import { z } from "zod";

// Client -> server

export const ClientMessage = z.discriminatedUnion("type", [
    z.object({ type: z.literal("ping") }),
]);

export type ClientMessage = z.infer<typeof ClientMessage>;

// Server -> client

export const ServerMessage = z.discriminatedUnion("type", [
    z.object({ type: z.literal("pong") }),
    z.object({
        type: z.literal("error"),
        message: z.string(),
    }),
]);

export type ServerMessage = z.infer<typeof ServerMessage>;
