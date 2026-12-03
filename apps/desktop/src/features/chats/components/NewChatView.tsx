import { Composer } from "@/features/chats/components/Composer";

export function NewChatView() {
    return (
        <div className="flex min-w-0 flex-1 flex-col items-center justify-center overflow-y-auto px-6 pb-[12vh]">
            <div className="flex w-full max-w-2xl flex-col gap-6">
                <div className="flex flex-col gap-1 text-center">
                    <h1 className="text-xl font-medium text-text">
                        What are we building?
                    </h1>
                </div>
                <Composer />
            </div>
        </div>
    );
}
