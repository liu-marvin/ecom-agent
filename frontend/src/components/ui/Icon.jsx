import { cn } from '../../lib/utils';
import {
  Activity,
  AlertCircle,
  AlertTriangle,
  Archive,
  ArchiveRestore,
  ArrowLeft,
  ArrowRight,
  ArrowUpDown,
  BarChart2,
  Bell,
  BellOff,
  Bookmark,
  Bot,
  Brain,
  Calendar,
  Check,
  CheckCircle,
  CheckCircle2,
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  ChevronUp,
  Circle,
  Clock,
  Cloud,
  Columns,
  Copy,
  Cpu,
  CreditCard,
  Database,
  DollarSign,
  Download,
  Edit2,
  ExternalLink,
  Eye,
  EyeOff,
  File,
  FileCheck,
  FileImage,
  FileMinus,
  FilePlus,
  FileSearch,
  FileText,
  FileX,
  Film,
  Filter,
  Folder,
  FolderOpen,
  FolderPlus,
  Funnel,
  GitBranch,
  GitCompare,
  GitMerge,
  Globe,
  Hammer,
  HardDrive,
  Hash,
  History,
  Home,
  Image,
  Info,
  Key,
  Layers,
  LayoutDashboard,
  Link,
  Loader2,
  Lock,
  LogIn,
  LogOut,
  Mail,
  Menu,
  MessageSquare,
  Minus,
  Monitor,
  Moon,
  MoreHorizontal,
  MoreVertical,
  Package,
  Package2,
  Palette,
  PictureInPicture2,
  Play,
  Plus,
  PlusCircle,
  Receipt,
  RefreshCw,
  RotateCcw,
  Save,
  Search,
  Send,
  Server,
  Settings,
  Shield,
  ShieldCheck,
  ShoppingCart,
  SlidersHorizontal,
  Sparkles,
  Square,
  Star,
  Store,
  Sun,
  Table,
  Tag,
  Terminal,
  Timer,
  ToggleLeft,
  ToggleRight,
  Trash2,
  TrendingDown,
  TrendingUp,
  Truck,
  Unlock,
  Upload,
  User,
  UserCheck,
  UserPlus,
  UserX,
  Users,
  Wifi,
  WifiOff,
  Wrench,
  X,
  XCircle,
  Zap,
} from 'lucide-react';

const ICON_MAP = {
  // Navigation & Layout
  'layout-dashboard': LayoutDashboard,
  home: Home,
  archive: Archive,
  'archive-restore': ArchiveRestore,
  package: Package,
  'package-2': Package2,
  'file-text': FileText,
  truck: Truck,
  store: Store,
  settings: Settings,
  'chevron-left': ChevronLeft,
  'chevron-right': ChevronRight,
  'chevron-down': ChevronDown,
  'chevron-up': ChevronUp,
  'arrow-left': ArrowLeft,
  'arrow-right': ArrowRight,
  'arrow-up-down': ArrowUpDown,
  menu: Menu,
  x: X,
  'more-horizontal': MoreHorizontal,
  'more-vertical': MoreVertical,

  // Theme
  sun: Sun,
  moon: Moon,

  // Actions
  plus: Plus,
  'plus-circle': PlusCircle,
  minus: Minus,
  'trash-2': Trash2,
  'edit-2': Edit2,
  copy: Copy,
  check: Check,
  'check-circle': CheckCircle,
  'refresh-cw': RefreshCw,
  'rotate-ccw': RotateCcw,
  download: Download,
  upload: Upload,
  search: Search,
  filter: Filter,
  funnel: Funnel,
  save: Save,
  send: Send,
  eye: Eye,
  'eye-off': EyeOff,
  'external-link': ExternalLink,
  link: Link,
  play: Play,
  square: Square,

  // Status
  'alert-circle': AlertCircle,
  'check-circle-2': CheckCircle2,
  'x-circle': XCircle,
  'alert-triangle': AlertTriangle,
  info: Info,
  'loader-2': Loader2,
  zap: Zap,
  sparkles: Sparkles,
  star: Star,
  circle: Circle,

  // Data
  database: Database,
  table: Table,
  columns: Columns,
  'bar-chart-2': BarChart2,
  'trending-up': TrendingUp,
  'trending-down': TrendingDown,
  activity: Activity,
  'git-compare': GitCompare,
  layers: Layers,
  hash: Hash,

  // Media
  image: Image,
  'file-image': FileImage,
  'picture-in-picture-2': PictureInPicture2,
  bookmark: Bookmark,
  film: Film,
  palette: Palette,

  // Commerce
  'shopping-cart': ShoppingCart,
  tag: Tag,
  'dollar-sign': DollarSign,
  'credit-card': CreditCard,
  receipt: Receipt,

  // System
  cpu: Cpu,
  'hard-drive': HardDrive,
  monitor: Monitor,
  server: Server,
  wifi: Wifi,
  'wifi-off': WifiOff,
  globe: Globe,
  lock: Lock,
  unlock: Unlock,
  key: Key,
  shield: Shield,
  'shield-check': ShieldCheck,
  terminal: Terminal,
  cloud: Cloud,

  // Time
  clock: Clock,
  calendar: Calendar,
  timer: Timer,
  history: History,

  // Communication
  mail: Mail,
  'message-square': MessageSquare,
  bell: Bell,
  'bell-off': BellOff,

  // Files
  file: File,
  'file-plus': FilePlus,
  'file-minus': FileMinus,
  'file-search': FileSearch,
  'file-check': FileCheck,
  'file-x': FileX,
  folder: Folder,
  'folder-open': FolderOpen,
  'folder-plus': FolderPlus,

  // User
  user: User,
  users: Users,
  'user-plus': UserPlus,
  'user-check': UserCheck,
  'user-x': UserX,
  'log-in': LogIn,
  'log-out': LogOut,

  // Settings
  'sliders-horizontal': SlidersHorizontal,
  sliders: SlidersHorizontal,
  'toggle-left': ToggleLeft,
  'toggle-right': ToggleRight,
  wrench: Wrench,
  hammer: Hammer,
  'git-branch': GitBranch,
  'git-merge': GitMerge,

  // AI
  bot: Bot,
  brain: Brain,
  'zap-icon': Zap,

  // Legacy camelCase aliases (compat for un-migrated views)
  tasks: LayoutDashboard,
  collection: Archive,
  listingDrafts: FileText,
  logistics: Truck,
  shops: Store,
  appConfig: Lock,
  arrowLeft: ArrowLeft,
  eyeOff: EyeOff,
  trash: Trash2,
  edit: Edit2,
  filePlus: FilePlus,
  robot: Bot,
  alertTriangle: AlertTriangle,
  externalLink: ExternalLink,
  stop: Square,
  trendingUp: TrendingUp,
  moreHorizontal: MoreHorizontal,
  chevronDown: ChevronDown,
  chevronRight: ChevronRight,
  chevronLeft: ChevronLeft,
  refresh: RefreshCw,
};

/**
 * 统一图标组件
 * 基于 Lucide React，支持 kebab-case 与历史 camelCase 别名
 */
export function Icon({
  name,
  size = 18,
  className,
  strokeWidth = 1.65,
  'aria-hidden': ariaHidden = true,
  'aria-label': ariaLabel,
  ...props
}) {
  const IconComponent = ICON_MAP[name];

  if (!IconComponent) {
    if (process.env.NODE_ENV !== 'production') {
      console.warn(`[Icon] 未找到图标: "${name}"`);
    }
    return null;
  }

  return (
    <IconComponent
      size={size}
      strokeWidth={strokeWidth}
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden={ariaLabel ? undefined : ariaHidden}
      aria-label={ariaLabel}
      className={cn('flex-shrink-0', className)}
      {...props}
    />
  );
}

/**
 * 图标按钮 - 用于工具栏、操作列等紧凑场景
 */
export function IconButton({
  icon,
  label,
  size = 'md',
  variant = 'ghost',
  onClick,
  disabled,
  'aria-label': ariaLabel,
  title,
  className,
  children,
  ...props
}) {
  const sizeClasses = {
    sm: 'w-8 h-8',
    md: 'w-9 h-9',
    lg: 'w-10 h-10',
  };

  const iconSizes = {
    sm: 15,
    md: 17,
    lg: 20,
  };

  const variantClasses = {
    ghost:
      'bg-transparent border-transparent hover:bg-surface-elevated hover:border-border-strong text-text-muted hover:text-primary',
    outline: 'bg-transparent border-border hover:bg-surface-elevated text-text',
    primary:
      'bg-primary border-primary text-primary-foreground hover:bg-primary-strong hover:border-primary',
    danger: 'bg-transparent border-danger-weak text-danger hover:bg-danger-weak hover:border-danger',
    subtle:
      'bg-surface-elevated border-border text-text-muted hover:bg-surface-overlay hover:border-border-strong',
  };

  return (
    <button
      type="button"
      onClick={onClick}
      disabled={disabled}
      aria-label={ariaLabel || label || title}
      title={title || label}
      className={cn(
        'inline-flex items-center justify-center rounded-lg border font-medium',
        'transition-all duration-fast ease-out cursor-pointer',
        'focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus',
        'disabled:opacity-50 disabled:cursor-not-allowed',
        sizeClasses[size] || sizeClasses.md,
        variantClasses[variant] || variantClasses.ghost,
        className
      )}
      {...props}
    >
      {children || (icon && <Icon name={icon} size={iconSizes[size] || 17} />)}
    </button>
  );
}

export default Icon;
