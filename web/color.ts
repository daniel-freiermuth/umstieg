/** One colour per train, so a train can be followed across all connections. */
export const trainColor = (t: number): string => `hsl(${String((t * 137.508) % 360)}, 70%, 45%)`;
