import { Icon as BaseIcon, IconButton as BaseIconButton } from './ui/Icon.jsx';

export const IconSize = {
  xs: 12,
  sm: 14,
  md: 16,
  lg: 20,
  xl: 24,
  '2xl': 28,
};

export const StrokeWidth = {
  thin: 1,
  normal: 1.5,
  thick: 2,
};

export const SemanticIcons = {
  nav: {
    dashboard: 'layout-dashboard',
    products: 'package',
    drafts: 'file-text',
    settings: 'settings',
  },
  action: {
    add: 'plus',
    addCircle: 'plus-circle',
    remove: 'minus',
    delete: 'trash-2',
    edit: 'edit-2',
    copy: 'copy',
    duplicate: 'copy',
    confirm: 'check',
    refresh: 'refresh-cw',
    retry: 'rotate-ccw',
    download: 'download',
    upload: 'upload',
    search: 'search',
    filter: 'filter',
    funnel: 'funnel',
    save: 'save',
    send: 'send',
    view: 'eye',
    hide: 'eye-off',
    external: 'external-link',
    more: 'more-horizontal',
    moreVertical: 'more-vertical',
    menu: 'menu',
    close: 'x',
    back: 'chevron-left',
    forward: 'chevron-right',
    expand: 'chevron-down',
    collapse: 'chevron-up',
  },
  status: {
    success: 'check-circle-2',
    error: 'x-circle',
    warning: 'alert-triangle',
    info: 'info',
    loading: 'loader-2',
    running: 'zap',
    pending: 'alert-circle',
    idle: 'circle',
    ai: 'sparkles',
    favorite: 'star',
  },
  data: {
    database: 'database',
    table: 'table',
    columns: 'columns',
    chart: 'bar-chart-2',
    trendUp: 'trending-up',
    trendDown: 'trending-down',
    activity: 'activity',
    compare: 'git-compare',
  },
  media: {
    image: 'image',
    fileImage: 'file-image',
    gallery: 'picture-in-picture-2',
  },
  commerce: {
    cart: 'shopping-cart',
    tag: 'tag',
    price: 'dollar-sign',
    payment: 'credit-card',
    receipt: 'receipt',
    package: 'package-2',
  },
  system: {
    cpu: 'cpu',
    storage: 'hard-drive',
    monitor: 'monitor',
    server: 'server',
    online: 'wifi',
    offline: 'wifi-off',
    global: 'globe',
    locked: 'lock',
    unlocked: 'unlock',
    apiKey: 'key',
    secure: 'shield',
    terminal: 'terminal',
  },
  time: {
    clock: 'clock',
    calendar: 'calendar',
    timer: 'timer',
    history: 'history',
  },
  comm: {
    email: 'mail',
    message: 'message-square',
    notification: 'bell',
    notificationOff: 'bell-off',
  },
  file: {
    file: 'file',
    newFile: 'file-plus',
    removeFile: 'file-minus',
    searchFile: 'file-search',
    doneFile: 'file-check',
    failedFile: 'file-x',
    folder: 'folder',
    openFolder: 'folder-open',
    newFolder: 'folder-plus',
    archive: 'archive',
    restore: 'archive-restore',
  },
  user: {
    user: 'user',
    team: 'users',
    invite: 'user-plus',
    verified: 'user-check',
    remove: 'user-x',
    login: 'log-in',
    logout: 'log-out',
  },
  setting: {
    sliders: 'sliders-horizontal',
    off: 'toggle-left',
    on: 'toggle-right',
    tools: 'wrench',
    build: 'hammer',
    branch: 'git-branch',
    merge: 'git-merge',
  },
  ai: {
    bot: 'bot',
    brain: 'brain',
    magic: 'zap-icon',
  },
};

export function Icon(props) {
  return <BaseIcon {...props} />;
}

export function IconButton(props) {
  return <BaseIconButton {...props} />;
}

export function SIcon({ category, name, ...props }) {
  const iconName = SemanticIcons[category]?.[name];
  if (!iconName) {
    console.warn(`Semantic icon "${category}.${name}" not found`);
    return null;
  }
  return <BaseIcon name={iconName} {...props} />;
}

export default Icon;
