---
name: animation
description: Design motion and timing, maintain physical relationships and verify rendered frames across a loop.
---
Read motion for linked movement and frames for exported playback. Use document.preview with times_ms for self-contained SVG or HTML. Examine the moving parts and the loop seam before delivery.

Specify duration, frame rate or time base, loop behavior, pivots and contact points. Separate fixed and moving layers. Derive linked movements from a common clock and coordinate system. For a pedal cycle, compute both feet from opposite crank angles, then solve the leg poses from the hips to those endpoints. Preserve segment lengths and consistent joint bends.

Set key poses, easing and secondary motion. Keep attached objects in contact through intermediate poses. Match position and velocity at a loop boundary. Check occlusion, transforms and bounds.

Play the exported artifact in a compatible renderer. Compare rendered frames at extrema, intermediate phases and just before and after the loop seam. Step frame by frame through fast contacts or suspected slips. Check that the intended parts actually move and that stationary parts stay fixed. When playback is unavailable, report exactly which geometry or timing checks ran and leave visual playback unverified.
