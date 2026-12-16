//! Small future combinators used by generated include loading.

use std::future::{Future, poll_fn};
use std::pin::pin;
use std::task::Poll;

/// Await two futures concurrently.
pub async fn join2<A, B, FA, FB>(a: FA, b: FB) -> (A, B)
where
    FA: Future<Output = A>,
    FB: Future<Output = B>,
{
    let mut a = pin!(a);
    let mut b = pin!(b);
    let mut out_a = None;
    let mut out_b = None;
    poll_fn(|cx| {
        if out_a.is_none()
            && let Poll::Ready(value) = a.as_mut().poll(cx)
        {
            out_a = Some(value);
        }
        if out_b.is_none()
            && let Poll::Ready(value) = b.as_mut().poll(cx)
        {
            out_b = Some(value);
        }
        if out_a.is_some() && out_b.is_some() {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    })
    .await;
    (out_a.unwrap(), out_b.unwrap())
}

/// Await three futures concurrently.
pub async fn join3<A, B, C, FA, FB, FC>(a: FA, b: FB, c: FC) -> (A, B, C)
where
    FA: Future<Output = A>,
    FB: Future<Output = B>,
    FC: Future<Output = C>,
{
    let mut a = pin!(a);
    let mut b = pin!(b);
    let mut c = pin!(c);
    let mut out_a = None;
    let mut out_b = None;
    let mut out_c = None;
    poll_fn(|cx| {
        if out_a.is_none()
            && let Poll::Ready(value) = a.as_mut().poll(cx)
        {
            out_a = Some(value);
        }
        if out_b.is_none()
            && let Poll::Ready(value) = b.as_mut().poll(cx)
        {
            out_b = Some(value);
        }
        if out_c.is_none()
            && let Poll::Ready(value) = c.as_mut().poll(cx)
        {
            out_c = Some(value);
        }
        if out_a.is_some() && out_b.is_some() && out_c.is_some() {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    })
    .await;
    (out_a.unwrap(), out_b.unwrap(), out_c.unwrap())
}

/// Await four futures concurrently.
pub async fn join4<A, B, C, D, FA, FB, FC, FD>(a: FA, b: FB, c: FC, d: FD) -> (A, B, C, D)
where
    FA: Future<Output = A>,
    FB: Future<Output = B>,
    FC: Future<Output = C>,
    FD: Future<Output = D>,
{
    let mut a = pin!(a);
    let mut b = pin!(b);
    let mut c = pin!(c);
    let mut d = pin!(d);
    let mut out_a = None;
    let mut out_b = None;
    let mut out_c = None;
    let mut out_d = None;
    poll_fn(|cx| {
        if out_a.is_none()
            && let Poll::Ready(value) = a.as_mut().poll(cx)
        {
            out_a = Some(value);
        }
        if out_b.is_none()
            && let Poll::Ready(value) = b.as_mut().poll(cx)
        {
            out_b = Some(value);
        }
        if out_c.is_none()
            && let Poll::Ready(value) = c.as_mut().poll(cx)
        {
            out_c = Some(value);
        }
        if out_d.is_none()
            && let Poll::Ready(value) = d.as_mut().poll(cx)
        {
            out_d = Some(value);
        }
        if out_a.is_some() && out_b.is_some() && out_c.is_some() && out_d.is_some() {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    })
    .await;
    (
        out_a.unwrap(),
        out_b.unwrap(),
        out_c.unwrap(),
        out_d.unwrap(),
    )
}
