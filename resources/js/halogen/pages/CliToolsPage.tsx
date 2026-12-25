import CLIToolsPageClient from '@/features/dashboard/cli-tools/CLIToolsPageClient';
import RouterPageShell from '../RouterPageShell';

export default function CliToolsPage({ props }: { props?: { machineId?: string } }) {
    return (
        <RouterPageShell>
            <CLIToolsPageClient machineId={props?.machineId ?? 'local'} />
        </RouterPageShell>
    );
}
