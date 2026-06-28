import React from "react";

interface StatusLightProps {
  color: string;
  label: string;
}

const COLOR_MAP: Record<string, string> = {
  green: "#22c55e",
  yellow: "#eab308",
  blue: "#3b82f6",
  red: "#ef4444",
  white: "#d1d5db",
};

const StatusLight: React.FC<StatusLightProps> = ({ color, label }) => {
  const fill = COLOR_MAP[color] || "#d1d5db";

  return (
    <div className="status-light">
      <svg width="12" height="12" viewBox="0 0 12 12">
        <circle cx="6" cy="6" r="5" fill={fill} opacity="0.9" />
        <circle cx="6" cy="6" r="5" fill="none" stroke={fill} strokeWidth="1" opacity="0.4">
          <animate
            attributeName="opacity"
            values="0.4;0.8;0.4"
            dur="2s"
            repeatCount="indefinite"
          />
        </circle>
      </svg>
      <span className="status-label">{label}</span>
    </div>
  );
};

export default StatusLight;
