/** The folder a new machine is asked for: how it is written for each system, what the environment is named after, and which reported directory it is. */
import { describe, expect, it } from 'vitest';

import { commandFor } from '@/features/resources/machines/Enrollment';
import { defaultFolder, folderName, reportedFolder } from '@/features/resources/machines/FirstFolder';
import type { EnrollmentToken } from '@/generated/api-types';

const token = (command: string): EnrollmentToken => ({ token: 'oenr_x.y', expires_at: '2030-01-01T00:00:00Z', commands: { linux: command, macos: command, windows: command } });
const options = { foreground: false, instance: '', node: false } as const;

describe('the folder for work', () => {
  it('starts as the person\'s own place in the machine\'s way of writing it', () => {
    expect(defaultFolder('linux')).toBe('~/orch');
    expect(defaultFolder('macos')).toBe('~/orch');
    expect(defaultFolder('windows')).toBe('%USERPROFILE%\\orch');
  });

  it('goes into the command as the installer\'s own option, quoted for the shell it is pasted into', () => {
    expect(commandFor(token('install.sh --url u'), 'linux', { ...options, folder: '~/orch' })).toBe("install.sh --url u --folder '~/orch'");
    expect(commandFor(token('install.sh --url u'), 'macos', { ...options, folder: "~/o'rch" })).toBe("install.sh --url u --folder '~/o'\\''rch'");
    expect(commandFor(token('& install.ps1 -Url u'), 'windows', { ...options, folder: '%USERPROFILE%\\orch' })).toBe("& install.ps1 -Url u -Folder '%USERPROFILE%\\orch'");
  });

  it('is left out when it is empty, and for a node', () => {
    expect(commandFor(token('install.sh --url u'), 'linux', { ...options, folder: '  ' })).toBe('install.sh --url u');
    expect(commandFor(token('install.sh --url u'), 'linux', options)).toBe('install.sh --url u');
    expect(commandFor(token('install-node.sh'), 'linux', { ...options, node: true, folder: '~/orch' })).toBe('install-node.sh');
  });

  it('is written before the start command the foreground choice adds', () => {
    expect(commandFor(token('install.sh --url u'), 'linux', { ...options, foreground: true, folder: '~/orch' }))
      .toMatch(/^install\.sh --url u --no-service --folder '~\/orch' && "\$HOME\/\.local\/bin\/orch-connector" --data-dir .* run$/u);
  });
});

describe('the first environment\'s name and directory', () => {
  it('is named after the last part of the folder', () => {
    expect(folderName('~/orch')).toBe('orch');
    expect(folderName('%USERPROFILE%\\work\\orch\\')).toBe('orch');
    expect(folderName('/srv/projects/')).toBe('projects');
  });

  it('is the reported directory that ends in the same path under the home', () => {
    expect(reportedFolder(['/srv/data', '/root/orch'], '~/orch')).toBe('/root/orch');
    expect(reportedFolder(['/Users/ada/Orch'], '~/orch')).toBe('/Users/ada/Orch');
    expect(reportedFolder(['\\\\?\\C:\\Users\\ada\\orch'], '%USERPROFILE%\\orch')).toBe('\\\\?\\C:\\Users\\ada\\orch');
    expect(reportedFolder(['/root/orch2', '/root/notorch'], '~/orch')).toBeNull();
  });

  it('is the same path for an absolute folder', () => {
    expect(reportedFolder(['/srv/work', '/root/work'], '/srv/work/')).toBe('/srv/work');
    expect(reportedFolder(['/root/srv/work'], '/srv/work')).toBeNull();
    expect(reportedFolder([], '~/orch')).toBeNull();
  });
});
