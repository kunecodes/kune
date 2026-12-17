// Live sockets by account, then device. Routing only ever looks inside the sender's own
// account, so a frame can't reach another account's device even with the same device ID.
export class Registry<S> {
    private readonly accounts = new Map<string, Map<string, S>>();

    get(userId: string, deviceId: string): S | undefined {
        return this.accounts.get(userId)?.get(deviceId);
    }

    // Returns the socket this one replaces.
    set(userId: string, deviceId: string, socket: S): S | undefined {
        let devices = this.accounts.get(userId);
        if (!devices) this.accounts.set(userId, (devices = new Map()));
        const previous = devices.get(deviceId);
        devices.set(deviceId, socket);
        return previous;
    }

    // Only removes `socket` if it's still the device's current one.
    delete(userId: string, deviceId: string, socket: S): boolean {
        const devices = this.accounts.get(userId);
        if (devices?.get(deviceId) !== socket) return false;
        devices.delete(deviceId);
        if (devices.size === 0) this.accounts.delete(userId);
        return true;
    }

    account(userId: string): Iterable<S> {
        return this.accounts.get(userId)?.values() ?? [];
    }

    count(userId: string): number {
        return this.accounts.get(userId)?.size ?? 0;
    }

    *all(): Iterable<S> {
        for (const devices of this.accounts.values()) yield* devices.values();
    }
}
