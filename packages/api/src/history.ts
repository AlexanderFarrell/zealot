import { get_json, post_json } from "@websoil/engine";
import { BaseAPI } from "./common";

/** One field change in an item's history. */
export interface HistoryChange {
    revision_id: number;
    /** `item`, or the child row's table: `comment`, `time_block`, ... */
    table: string;
    row_id: number;
    /** A column (`title`, `content`), `attr:<key>`, `types`, `created`, or `deleted`. */
    field: string;
    before: unknown;
    after: unknown;
}

/** One save: who made it, when, and what changed. */
export interface HistoryEntry {
    change_set_id: number;
    /** Milliseconds since the epoch. */
    edited_at: number;
    account_id: number | null;
    username: string | null;
    device: string | null;
    /** The client that made it: `cli`, `mcp: claude-code`, `web`, `desktop`... */
    client?: string | null;
    rule_id: number | null;
    changes: HistoryChange[];
}

export type RollbackStatus = "restored" | "partial" | "skipped";

export interface RollbackRow {
    table: string;
    row_id: number;
    item_id: number | null;
    label: string;
    status: RollbackStatus;
    restored: string[];
    kept: { field: string; by: string | null }[];
}

export interface RollbackPlan {
    user: string;
    since: number;
    restored: number;
    partial: number;
    skipped: number;
    rows: RollbackRow[];
    applied: boolean;
}

export type RestoreMode = "version" | "field";

export class HistoryAPI extends BaseAPI {
    /** An item's history, newest save first. */
    async ForItem(item_id: number): Promise<HistoryEntry[]> {
        const result = await get_json(`${this.baseUrl}/history/item/${item_id}`);
        return result.entries as HistoryEntry[];
    }

    /**
     * `version` puts the row back as it was right after the revision's save
     * (restoring a deleted item too); `field` puts only that field back as it
     * was before. Returns the fields written.
     */
    async Restore(revision_id: number, mode: RestoreMode): Promise<string[]> {
        const result = await post_json(`${this.baseUrl}/history/revision/${revision_id}/restore`, { mode });
        return result.fields as string[];
    }

    /** What undoing `user`'s changes since `since` (ms) would do. Nothing changes. */
    async RollbackPreview(user: string, since: number): Promise<RollbackPlan> {
        const query = new URLSearchParams({ user, since: String(since) });
        return await get_json(`${this.baseUrl}/history/rollback?${query}`) as RollbackPlan;
    }

    async RollbackApply(user: string, since: number): Promise<RollbackPlan> {
        return await post_json(`${this.baseUrl}/history/rollback`, { user, since: String(since) }) as RollbackPlan;
    }
}
