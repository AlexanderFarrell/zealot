import { delete_req, get_json, post_json } from "@websoil/engine";
import { BaseAPI } from "./common";

/** A key: one user on one device (Sync v2, Z-E17-004). */
export interface DeviceKey {
    api_key_id: number;
    account_id: number;
    username: string;
    /** `person`, `agent` or `rules`. */
    user_kind: string;
    device: string;
    created_at: string;
    /** When it last authenticated a request; null if never. */
    last_used_at: string | null;
}

export interface IssuedKey {
    key: string;
    api_key_id: number;
    device: string;
    created_at: string;
}

export interface AgentUser {
    account_id: number;
    username: string;
    created_at: string;
}

/** The Devices list, key issue and revoke, and agent users. */
export class DevicesAPI extends BaseAPI {
    public async list(): Promise<DeviceKey[]> {
        return await get_json(`${this.baseUrl}/account/devices`) as DeviceKey[];
    }

    /** Issues a key for a user (yourself when `userId` is null) on a named device; the key that user had there stops working. */
    public async issue(device: string, userId: number | null): Promise<IssuedKey> {
        return await post_json(`${this.baseUrl}/account/devices`, { device, user_id: userId }) as IssuedKey;
    }

    public async revoke(apiKeyId: number): Promise<void> {
        await delete_req(`${this.baseUrl}/account/devices/${apiKeyId}`);
    }

    public async agents(): Promise<AgentUser[]> {
        return await get_json(`${this.baseUrl}/account/agents`) as AgentUser[];
    }

    public async addAgent(username: string): Promise<AgentUser> {
        return await post_json(`${this.baseUrl}/account/agents`, { username }) as AgentUser;
    }
}
