import type {CodegenTypes, TurboModule} from 'react-native';
import {TurboModuleRegistry} from 'react-native';

export type Peer = {
  id: string;
  name: string;
  ip: string;
  outbound: boolean;
  vnet: boolean;
  path: string;
  routeKey: string;
  latency: number | null;
};

export type PingResult = {
  outcome: string;
  rttMs: number | null;
  routeKey: string | null;
};

export type Pairing = {
  code: string;
  verificationUrl: string;
  fingerprint: string;
  device: string;
  submitting: boolean;
};

export type NetworkState = {
  locale: string;
  network: string;
  device: string;
  ip: string;
  route: string;
  running: boolean;
  online: boolean;
  switching: boolean;
  pending: boolean;
  pairing: Pairing | null;
  peers: Peer[];
  up: number;
  down: number;
  error: string | null;
};

export interface Spec extends TurboModule {
  readonly onState: CodegenTypes.EventEmitter<NetworkState>;
  refresh(): Promise<NetworkState>;
  login(address: string): Promise<void>;
  openBrowser(): void;
  join(token: string): Promise<void>;
  cancel(): Promise<void>;
  recover(): Promise<void>;
  leave(): Promise<void>;
  setConnected(enabled: boolean): void;
  copyAddress(ip: string): void;
  ping(nodeId: string): Promise<PingResult>;
  cancelPing(): void;
  clearError(): void;
}

export default TurboModuleRegistry.get<Spec>('Ice3tier');
