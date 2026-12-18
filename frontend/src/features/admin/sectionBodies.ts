/** The code of each section of Management, one chunk each, and the means to start fetching one. Kept apart from `Management.tsx` so that the
 * route can ask for a section's code as its address is entered without the frame of Management being part of what the route holds. */
import { lazyPart, type LazyPart } from '@/features/files/lazy';
import { isSection, type SectionId, type SectionProps } from '@/features/admin/sections';

type Body = LazyPart<SectionProps>;

/** Each section is its own chunk: Management is opened by few, and a chart library or a long form is not for the rest. */
export const BODIES: Record<Exclude<SectionId, 'storage'>, Body> = {
  system: lazyPart(() => import('@/features/admin/System').then((module) => ({ default: module.System }))),
  overview: lazyPart(() => import(/* first-screen: /admin/overview */ '@/features/admin/Overview').then((module) => ({ default: module.Overview }))),
  tokens: lazyPart(() => import('@/features/admin/Tokens').then((module) => ({ default: module.Tokens }))),
  users: lazyPart(() => import('@/features/admin/Users').then((module) => ({ default: module.Users }))),
  orgs: lazyPart(() => import('@/features/admin/Organizations').then((module) => ({ default: module.Organizations }))),
  everything: lazyPart(() => import('@/features/admin/Everything').then((module) => ({ default: module.Everything }))),
  'sign-in': lazyPart(() => import('@/features/admin/SignIn').then((module) => ({ default: module.SignIn }))),
  email: lazyPart(() => import('@/features/admin/Channels').then((module) => ({ default: module.Channels }))),
  hosts: lazyPart(() => import('@/features/admin/Hosts').then((module) => ({ default: module.Hosts }))),
  gateways: lazyPart(() => import('@/features/admin/Gateways').then((module) => ({ default: module.Gateways }))),
  runtimes: lazyPart(() => import('@/features/admin/Runtimes').then((module) => ({ default: module.Runtimes }))),
  templates: lazyPart(() => import('@/features/admin/Templates').then((module) => ({ default: module.Templates }))),
  mcp: lazyPart(() => import('@/features/admin/Mcp').then((module) => ({ default: module.Mcp }))),
  capabilities: lazyPart(() => import('@/features/admin/Capabilities').then((module) => ({ default: module.Capabilities }))),
  harnesses: lazyPart(() => import('@/features/admin/Harnesses').then((module) => ({ default: module.Harnesses }))),
  agents: lazyPart(() => import('@/features/admin/Agents').then((module) => ({ default: module.Agents }))),
  plugins: lazyPart(() => import('@/features/admin/Plugins').then((module) => ({ default: module.Plugins }))),
  defaults: lazyPart(() => import('@/features/admin/AccessDefaults').then((module) => ({ default: module.AccessDefaults }))),
  rates: lazyPart(() => import('@/features/admin/Rates').then((module) => ({ default: module.Rates }))),
  settings: lazyPart(() => import('@/features/admin/Settings').then((module) => ({ default: module.Settings }))),
  'semantic-search': lazyPart(() => import('@/features/admin/SemanticSearch').then((module) => ({ default: module.SemanticSearch }))),
  pki: lazyPart(() => import('@/features/admin/Pki').then((module) => ({ default: module.Pki }))),
  audit: lazyPart(() => import('@/features/admin/Audit').then((module) => ({ default: module.Audit }))),
};

/** Starts fetching a section's code, for the route to ask as the address is entered: the section is drawn at once if it has arrived by the time
 * Management draws, and with a skeleton in its place if it has not. */
export function preloadSection(section: string): Promise<void> {
  return isSection(section) && section !== 'storage' ? BODIES[section].preload() : Promise.resolve();
}

