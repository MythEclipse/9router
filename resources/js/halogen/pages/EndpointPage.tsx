import EndpointPageClient from '@/features/dashboard/endpoint/EndpointPageClient';
import RouterPageShell from '../RouterPageShell';

export default function EndpointPage({ props }: { props?: { machineId?: string } }) {
    return (
        <RouterPageShell>
            <EndpointPageClient machineId={props?.machineId ?? 'local'} />
        </RouterPageShell>
    );
}
