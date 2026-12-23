import { cloudflare } from "@cloudflare/vite-plugin";
import { defineConfig } from "vite";
import { pagePlugin } from "./admin/build.ts";

export default defineConfig({ plugins: [pagePlugin, cloudflare()] });
