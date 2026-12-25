import ToolDetailClient from '@/features/dashboard/cli-tools/[toolId]/ToolDetailClient';
import { useParams } from '@/lib/navigation';
import RouterPageShell from '../RouterPageShell';

export default function CliToolDetailPage({
    props,
}: {
    props?: { machineId?: string; params?: { toolId?: string } };
}) {
    const params = useParams<{ toolId?: string }>();
    const toolId = params.toolId ?? props?.params?.toolId ?? '';
    return (
        <RouterPageShell>
            <ToolDetailClient toolId={toolId} machineId={props?.machineId ?? 'local'} />
        </RouterPageShell>
    );
}
