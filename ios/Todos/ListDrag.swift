import Foundation

// Use displacement from the starting point, never accumulated movement. A
// reversal can unwind the whole transition even after crossing the midpoint.
struct ListDrag {
    let progress: CGFloat
    private let distance: CGFloat
    private let direction: CGFloat

    init(from view: TodoView, translation: CGFloat, width: CGFloat) {
        direction = view == .personal ? -1 : 1
        distance = direction * translation
        progress = min(1, max(0, distance / width))
    }

    func shouldSwitch(velocity: CGFloat, vertical: CGFloat) -> Bool {
        let speed = direction * velocity
        guard distance >= 48, distance > 2 * abs(vertical), speed > -250 else { return false }
        return progress >= 0.5 || speed >= 350
    }
}
