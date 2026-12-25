import ToolDetailClient from '@/features/dashboard/cli-tools/[toolId]/ToolDetailClient';

export default function CliToolDetail({ toolId, machineId = 'local' }: { toolId: string; machineId?: string }) {
    return <ToolDetailClient toolId={toolId} machineId={machineId} />;
}
