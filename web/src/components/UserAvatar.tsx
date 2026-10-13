import type { UserProfile } from '../services/api';
import { Emblem } from './Emblem';
import { Icon } from './Icons';

/** A user's avatar: their picture, the NOVA logo, or the person icon. */
export function UserAvatar({ user, size = 22 }: { user: UserProfile | null; size?: number }) {
  if (user?.avatar === 'logo') return <Emblem size={size + 10} />;
  if (user?.avatar) return <img className="user-avatar" src={user.avatar} alt="" width={size + 10} height={size + 10} />;
  return <Icon name="user" size={size} />;
}
