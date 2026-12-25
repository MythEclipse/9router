import CLIToolsPageClient from '@/features/dashboard/cli-tools/CLIToolsPageClient';

export default function CliTools({ machineId = 'local' }: { machineId?: string }) {
    return <CLIToolsPageClient machineId={machineId} />;
}
