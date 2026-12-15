Choose a coordinate system and parent transforms for the fixed frame, crank, pedals and limbs. For period T use angle θ = 2π(t mod T)/T. With center C and radius r the pedal centers are C ± r(cos θ,sin θ). Keep the platform level using a counter-rotation. Subtract the transformed foot contact offset to locate the ankle A.

For hip H and segment lengths a,b compute d=|A−H|. Keep |a−b| ≤ d ≤ a+b over the full cycle. Adjust geometry if unreachable. For nonzero d let u=(A−H)/d, x=(a²−b²+d²)/(2d). The knee is H+xu ± sqrt(max(0,a²−x²))·perp(u). Choose a consistent bend and handle a folded singularity by continuity. Derive foot and limb transforms from the same pose.

Sample intermediate phases as well as authored keys. Measure contact error in output coordinates. Independent interpolation of rotations and translations can slip between matching keys. Increase sampling density or derive both from the same clock. Check layer order at crossings.
