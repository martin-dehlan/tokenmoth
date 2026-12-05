// Server env. Every non-public env read of the app goes through it; a client
// module that imports it fails the build (server-only) and check_web_layers.
import "server-only";
import { publicEnv } from "./env.public";
import { parseServerEnv } from "./serverEnvSchema";

export const env = parseServerEnv({ TOKENMOTH_API_URL: process.env.TOKENMOTH_API_URL }, publicEnv);
