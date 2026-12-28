import UIKit

@main
final class AppDelegate: UIResponder, UIApplicationDelegate {}

@objc(SceneDelegate)
final class SceneDelegate: UIResponder, UIWindowSceneDelegate {
    var window: UIWindow?

    func scene(
        _ scene: UIScene, willConnectTo session: UISceneSession,
        options: UIScene.ConnectionOptions
    ) {
        guard let scene = scene as? UIWindowScene else { return }
        let window = UIWindow(windowScene: scene)
        window.rootViewController = Screen()
        window.makeKeyAndVisible()
        self.window = window
    }
}

final class Screen: UIViewController, CAAnimationDelegate, UIScrollViewDelegate {
    var frames = 0, shown = false
    func box(_ row: Int) -> UIView {
        let box = UIView(frame: CGRect(x: 0, y: 60 + row * 30, width: 20, height: 20))
        box.backgroundColor = .blue
        view.addSubview(box)
        return box
    }

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        if shown { return }
        shown = true
        view.backgroundColor = .white
        Cases.shared.start()

        let moved = box(0)
        UIView.animate(withDuration: due, delay: 0, options: .curveLinear) {
            moved.frame.origin.x = 200
        } completion: { _ in note("UIView.animate, completion") }
        DispatchQueue.main.asyncAfter(deadline: .now() + due / 2) {
            note("UIView.animate, half way", ["at": moved.layer.presentation()!.frame.origin.x / 200])
        }
        let later = box(1)
        UIView.animate(withDuration: due / 2, delay: due / 2) { later.alpha = 0 } completion: { _ in
            note("UIView.animate, after a delay")
        }
        let sprung = box(2)
        UIView.animateKeyframes(withDuration: due, delay: 0) {
            UIView.addKeyframe(withRelativeStartTime: 0.5, relativeDuration: 0.5) { sprung.frame.origin.x = 200 }
        } completion: { _ in note("UIView.animateKeyframes") }
        let driven = box(3)
        let animator = UIViewPropertyAnimator(duration: due, curve: .linear) { driven.frame.origin.x = 200 }
        animator.addCompletion { _ in note("UIViewPropertyAnimator") }
        animator.startAnimation()

        let turned = box(4)
        let turn = CABasicAnimation(keyPath: "transform.rotation")
        turn.toValue = Double.pi
        turn.duration = due
        turn.delegate = self
        CATransaction.begin()
        CATransaction.setCompletionBlock { note("CATransaction completion") }
        turned.layer.add(turn, forKey: "turn")
        CATransaction.commit()

        let link = CADisplayLink(target: self, selector: #selector(frame))
        link.add(to: .main, forMode: .common)

        let scroll = UIScrollView(frame: CGRect(x: 0, y: 300, width: 100, height: 100))
        scroll.contentSize = CGSize(width: 100, height: 1000)
        scroll.delegate = self
        view.addSubview(scroll)
        scroll.setContentOffset(CGPoint(x: 0, y: 500), animated: true)
        note("armed")
    }
    func animationDidStop(_ anim: CAAnimation, finished: Bool) { note("CABasicAnimation, delegate", ["finished": finished]) }
    var first: CFTimeInterval?
    @objc func frame(_ link: CADisplayLink) {
        frames += 1
        first = first ?? link.timestamp
        if link.timestamp - first! < due - 0.03 { return }
        note("CADisplayLink", ["frames": frames])
        link.invalidate()
    }
    func scrollViewDidEndScrollingAnimation(_ s: UIScrollView) { note("extra: an animated scroll", ["y": s.contentOffset.y]) }
}
